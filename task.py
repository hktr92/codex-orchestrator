#!/usr/bin/env python3
"""Bootstrap Codex dispatcher, imported from the EPS task.py workflow.
Local state and validated batch publication. No automatic merge; no global session resume.
"""
import argparse
import csv
import fcntl
import json
import os
import re
import shlex
import shutil
import sqlite3
import subprocess
import sys
import time
from contextlib import contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parent
TASKS = ROOT / 'tasks'
EFFORTS = {'low', 'medium', 'high', 'xhigh', 'max'}
PREAMBLE = ('You are already inside the worker launched by task.py. Execute this task directly. '
            'Do not invoke task.py, Codex or nested agents. Read AGENTS.md and the relevant approved project documentation. '
            'Use isolated test fixtures; do not modify unrelated environments or credentials. '
            'Preserve user edits. Do not stage, commit, push or merge; the host runner owns Git operations. '
            'Leave task changes in the worktree, report checks and blockers, and do not edit the active task specification.\n\n')


def git(*args):
    return subprocess.check_output(['git', *args], cwd=ROOT, text=True).strip()


def batch_branch(tid):
    return 'batch/' + tid.split('-')[0].lower()


def ref_exists(ref):
    return subprocess.run(['git', 'show-ref', '--verify', '--quiet', ref], cwd=ROOT).returncode == 0


def batch_ref(tid):
    ref = 'refs/heads/' + batch_branch(tid)
    return ref if ref_exists(ref) else 'refs/heads/main'


def batch_worktree(tid, *, create=False):
    branch = batch_branch(tid)
    ref = 'refs/heads/' + branch
    # NUL-delimited porcelain supports paths with whitespace and newlines.
    raw = subprocess.check_output(['git', 'worktree', 'list', '--porcelain', '-z'], cwd=ROOT, text=True)
    for record in raw.split('\0\0'):
        fields = record.split('\0')
        if 'branch ' + ref in fields:
            path = Path(next(f[9:] for f in fields if f.startswith('worktree '))).resolve()
            if not path.is_dir() or any(f.startswith('prunable') for f in fields):
                raise ValueError(f'Worktree {path} is missing/stale; inspect git worktree list before recovery')
            return path
    common = (ROOT / git('rev-parse', '--git-common-dir')).resolve()
    checkout = common.parent
    path = checkout.with_name(checkout.name + '-worktrees') / tid.split('-')[0].lower()
    if not create:
        return path
    if path.exists() or path.is_symlink():
        raise ValueError(f'Worktree destination already exists: {path}; inspect it, no files overwritten')
    path.parent.mkdir(parents=True, exist_ok=True)
    if ref_exists(ref):
        git('worktree', 'add', str(path), branch)
    else:
        if not ref_exists('refs/heads/main'):
            raise ValueError('Local main is missing; fetch and create it first')
        git('worktree', 'add', '-b', branch, str(path), 'refs/heads/main')
    return path.resolve()


def clean():
    return not git('status', '--porcelain')


def assert_candidate(tid, path, original_spec, base_head):
    if git('branch', '--show-current') != batch_branch(tid):
        raise ValueError('Worktree branch changed; refusing to commit or publish')
    if not path.is_file() or path.read_bytes() != original_spec:
        raise ValueError('Active task specification changed; refusing to commit or publish')
    if subprocess.run(['git', 'merge-base', '--is-ancestor', base_head, 'HEAD'], cwd=ROOT).returncode:
        raise ValueError('Worktree history changed; refusing to commit or publish')


def push_validated(db, tid, head):
    branch = batch_branch(tid)
    if git('branch', '--show-current') != branch or git('rev-parse', 'HEAD') != head or not clean():
        raise ValueError('Publication requires the clean validated batch HEAD')
    if not db.execute('SELECT 1 FROM verified WHERE task=? AND head=?', (tid, head)).fetchone():
        raise ValueError('Current HEAD has no exact validation record for this task; use --validate-only')
    argv = ['git', '-c', 'push.followTags=false', 'push', 'origin', f'{head}:refs/heads/{branch}']
    print('+', shlex.join(argv), flush=True)
    env = dict(os.environ, GIT_TERMINAL_PROMPT='0', GIT_SSH_COMMAND=os.environ.get('GIT_SSH_COMMAND', 'ssh -o BatchMode=yes'))
    try:
        rc = subprocess.run(argv, cwd=ROOT, env=env, timeout=60, check=False).returncode
    except (OSError, subprocess.SubprocessError) as exc:
        print(f'Publication error: {exc}', file=sys.stderr)
        rc = 1
    if rc:
        print(f'Local validation preserved; publication failed. Retry: ./task.py {tid} --publish-only', file=sys.stderr)
        return 4
    print(f'Published {head[:12]} to origin/{branch}', flush=True)
    return 0


def state_dir():
    path = Path(git('rev-parse', '--git-common-dir'))
    path = (ROOT / path).resolve() / 'orchestrator-task-state'
    path.mkdir(parents=True, exist_ok=True)
    return path


@contextmanager
def exclusive(path):
    with (path / 'runner.lock').open('a') as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise ValueError('Another task is running in this repository; parallel runs are disabled.')
        yield


def open_db(path):
    db = sqlite3.connect(path / 'usage.sqlite3')
    db.row_factory = sqlite3.Row
    db.executescript('''
    CREATE TABLE IF NOT EXISTS runs (
      id INTEGER PRIMARY KEY, task TEXT NOT NULL, worktree TEXT NOT NULL,
      branch TEXT NOT NULL, model TEXT NOT NULL, effort TEXT NOT NULL,
      mode TEXT NOT NULL, started REAL NOT NULL, ended REAL,
      session TEXT, result TEXT NOT NULL DEFAULT 'running', exit_code INTEGER,
      validation_seconds REAL, head TEXT, pr INTEGER
    );
    CREATE TABLE IF NOT EXISTS turns (
      run_id INTEGER NOT NULL REFERENCES runs(id), ordinal INTEGER NOT NULL,
      input_tokens INTEGER, cached_input_tokens INTEGER, output_tokens INTEGER,
      reasoning_output_tokens INTEGER, PRIMARY KEY(run_id, ordinal)
    );
    CREATE TABLE IF NOT EXISTS verified (
      task TEXT NOT NULL, head TEXT NOT NULL, worktree TEXT NOT NULL,
      verified_at REAL NOT NULL, PRIMARY KEY(task, head)
    );
    ''')
    db.commit()
    return db


def task_specs():
    result = {}
    for path in sorted(TASKS.glob('*.md')):
        if path.name == 'README.md':
            continue
        content = path.read_text()
        if not content.startswith('---\n') or '\n---\n' not in content[4:]:
            raise ValueError(f'Missing frontmatter in {path.name}')
        front, _ = content[4:].split('\n---\n', 1)
        meta = json.loads(front)  # JSON is a YAML subset; avoids a PyYAML dependency.
        tid = meta['id']
        if not re.fullmatch(r'[A-Z][A-Z0-9]*-\d{4}', tid) or tid in result or not path.stem.startswith(tid + '-'):
            raise ValueError(f'Invalid or duplicate task ID: {tid}')
        if not re.fullmatch(r'[A-Za-z0-9._-]+', meta['codex']['model']) or meta['codex']['effort'] not in EFFORTS:
            raise ValueError(f'Invalid Codex settings in {path.name}')
        for field in ('preflight', 'validation'):
            commands = meta.get(field, [])
            if not isinstance(commands, list) or any(not isinstance(c, list) or not c or any(not isinstance(a,str) or not a for a in c) for c in commands):
                raise ValueError(f'{tid}: {field} must contain argv arrays')
        if not meta.get('validation'):
            raise ValueError(f'{tid}: missing validation commands')
        result[tid] = (path, meta)
    for tid, (_, meta) in result.items():
        if any(dep not in result or dep == tid for dep in meta.get('depends_on', [])):
            raise ValueError(f'{tid}: unknown or self dependency')
    return result


def verified(db, tid, *, merged=False, ref="HEAD"):
    for row in db.execute('SELECT head FROM verified WHERE task=?', (tid,)):
        if subprocess.run(['git','merge-base','--is-ancestor',row['head'],ref], cwd=ROOT).returncode == 0:
            if not merged or any(subprocess.run(['git','merge-base','--is-ancestor',row['head'],ref], cwd=ROOT, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0 for ref in ('main','origin/main')):
                return True
    return False


def dependencies_ready(db, tid, meta, *, ref="HEAD"):
    return all(verified(db, dep, merged=dep.split('-')[0] != tid.split('-')[0], ref=ref) for dep in meta.get('depends_on', []))


def commands(items):
    for argv in items:
        print('+', shlex.join(argv), flush=True)
        try:
            rc = subprocess.run(argv, cwd=ROOT, check=False).returncode
        except OSError as exc:
            print(exc, file=sys.stderr)
            return 2
        if rc:
            return rc
    return 0


def doctor():
    missing = []
    for tool in ('git','codex','cargo','rustc','python3'):
        location = shutil.which(tool)
        print(f'{tool}: {location or "missing"}')
        if not location:
            missing.append(tool)
    if missing:
        return 2
    return commands([['git','--version'],['codex','--version'],['rustc','--version'],['cargo','--version'],['cargo','fmt','--version'],['cargo','clippy','--version']])


def check_publish_remote():
    env = dict(os.environ, GIT_TERMINAL_PROMPT='0', GIT_SSH_COMMAND=os.environ.get('GIT_SSH_COMMAND','ssh -o BatchMode=yes'))
    result = subprocess.run(['git','ls-remote','--exit-code','--heads','origin','main'],cwd=ROOT,env=env,timeout=12,stdout=subprocess.DEVNULL)
    return result.returncode == 0


def recent_sessions(db, tid, worktree):
    return db.execute('SELECT session, MAX(id) AS last_run FROM runs WHERE task=? AND worktree=? AND session IS NOT NULL GROUP BY session ORDER BY last_run DESC',(tid,str(worktree))).fetchall()


def record_turn(db, run_id, ordinal, usage):
    fields = ('input_tokens','cached_input_tokens','output_tokens','reasoning_output_tokens')
    values = [usage.get(k) if type(usage.get(k)) is int and usage[k]>=0 else None for k in fields]
    db.execute('INSERT INTO turns VALUES (?,?,?,?,?,?)',(run_id,ordinal,*values))
    db.commit()


def command_progress(kind, item, running):
    """Report command starts/finishes using Codex JSONL item IDs."""
    item_id = item.get('id', '?')
    if kind in ('item.started', 'item.updated'):
        if item_id not in running:
            running[item_id] = time.monotonic()
            command = json.dumps(item.get('command') or '(command unavailable)', ensure_ascii=False)
            print(f'▶ Running [{item_id}]: {command}', flush=True)
    elif kind == 'item.completed':
        started = running.pop(item_id, None)
        code = item.get('exit_code')
        status = item.get('status') or 'unknown'
        elapsed = f' in {time.monotonic() - started:.1f}s' if started is not None else ''
        indicator = '✓' if code == 0 and status == 'completed' else '✗' if code not in (0, None) or status in ('failed', 'declined') else '•'
        outcome = f'exit {code}' if code is not None else f'status {status}'
        suffix = '' if started is not None else ': ' + json.dumps(item.get('command') or '(command unavailable)', ensure_ascii=False)
        print(f'{indicator} Command [{item_id}] {outcome}{elapsed}{suffix}', flush=True)


def launch(db, run_id, cmd, prompt, expected):
    proc = subprocess.Popen(cmd,cwd=ROOT,stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,bufsize=1)
    ordinal, active, seen, failed = 0, False, None, False
    running_commands = {}
    try:
        proc.stdin.write(prompt); proc.stdin.close()
        for line in proc.stdout:
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                print('[non-JSON Codex output omitted]',flush=True); continue
            kind = event.get('type')
            if kind == 'thread.started':
                sid = event.get('thread_id')
                if not isinstance(sid,str) or not sid or (expected and sid != expected) or (seen and sid != seen):
                    raise ValueError('Codex reported missing/mismatched thread ID; stopped without fallback.')
                seen = sid
                db.execute('UPDATE runs SET session=? WHERE id=?',(sid,run_id)); db.commit()
                print(f'Session: {sid}',flush=True)
            elif kind == 'turn.started':
                active = True
            elif kind == 'turn.completed':
                if active:
                    ordinal += 1
                    record_turn(db,run_id,ordinal,event.get('usage') or {})
                    active = False
                    print(f'Turn {ordinal} usage: {event.get("usage")}',flush=True)
            elif kind == 'turn.failed':
                failed = True; active = False
                print('Codex turn failed: ' + json.dumps(event.get('error') or event.get('message') or event, ensure_ascii=False), file=sys.stderr, flush=True)
            elif kind in ('item.started', 'item.updated', 'item.completed'):
                item = event.get('item') or {}
                if item.get('type') == 'command_execution':
                    command_progress(kind, item, running_commands)
                elif kind == 'item.completed' and item.get('type') == 'agent_message':
                    print(item.get('text',''),flush=True)
            elif kind == 'error':
                print('Codex error: ' + json.dumps(event.get('message') or event.get('error') or event, ensure_ascii=False), file=sys.stderr, flush=True)
        rc = proc.wait()
        return rc or (2 if failed or not seen or not ordinal or active else 0)
    finally:
        if proc.poll() is None:
            proc.terminate()
            try: proc.wait(timeout=5)
            except subprocess.TimeoutExpired: proc.kill(); proc.wait()
        if proc.stdin and not proc.stdin.closed: proc.stdin.close()
        if proc.stdout: proc.stdout.close()


def report(db, fmt):
    rows = [dict(r) for r in db.execute('''SELECT r.*, COUNT(t.ordinal) AS measured_turns,
      CASE WHEN COUNT(t.ordinal)=COUNT(t.input_tokens) THEN SUM(t.input_tokens) END AS input_tokens,
      CASE WHEN COUNT(t.ordinal)=COUNT(t.cached_input_tokens) THEN SUM(t.cached_input_tokens) END AS cached_input_tokens,
      CASE WHEN COUNT(t.ordinal)=COUNT(t.output_tokens) THEN SUM(t.output_tokens) END AS output_tokens,
      CASE WHEN COUNT(t.ordinal)=COUNT(t.reasoning_output_tokens) THEN SUM(t.reasoning_output_tokens) END AS reasoning_output_tokens
      FROM runs r LEFT JOIN turns t ON r.id=t.run_id GROUP BY r.id ORDER BY r.id''')]
    for row in rows:
        row['duration_seconds'] = round(row['ended']-row['started'],3) if row['ended'] is not None else None
        row['usage_coverage'] = ('unknown' if not row['measured_turns'] or row['input_tokens'] is None or row['output_tokens'] is None else 'partial' if row['result'] not in ('validated','validation_failed','needs_commit') else 'reported_completed_turns')
    if fmt == 'json': print(json.dumps(rows,indent=2))
    elif rows:
        writer=csv.DictWriter(sys.stdout,fieldnames=rows[0].keys()); writer.writeheader(); writer.writerows(rows)


def main():
    global ROOT, TASKS
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('task',nargs='?'); parser.add_argument('--doctor',action='store_true')
    parser.add_argument('--validate-only',action='store_true'); parser.add_argument('--dry-run',action='store_true')
    parser.add_argument('--commit-existing', action='store_true', help='Authorize committing reviewed pre-existing worktree changes in validate/resume/continue mode')
    parser.add_argument('--publish-only', action='store_true', help='Retry push of the exact clean validated batch HEAD; no model or validation')
    parser.add_argument('--effort',choices=sorted(EFFORTS)); parser.add_argument('--model')
    parser.add_argument('--skip-publish-preflight',action='store_true'); parser.add_argument('--pr',type=int)
    group=parser.add_mutually_exclusive_group(); group.add_argument('--resume',nargs='?',const='task-latest'); group.add_argument('--continue',dest='continuation',action='store_true'); group.add_argument('--sessions',action='store_true')
    parser.add_argument('--report',choices=['json','csv']); args=parser.parse_args()
    if args.commit_existing and not (args.validate_only or args.resume is not None or args.continuation):
        parser.error('--commit-existing requires --validate-only, --resume or --continue')
    if args.publish_only and (args.validate_only or args.commit_existing or args.resume is not None or args.continuation or args.sessions or args.doctor or args.report or not args.task or args.task.lower() == 'next'):
        parser.error('--publish-only requires an explicit task ID and cannot be combined with other execution modes')
    if args.doctor: return doctor()
    specs=task_specs(); state=state_dir(); db=open_db(state)
    if args.report: report(db,args.report); return 0
    if not args.task: parser.error('task ID or next required')
    with exclusive(state):
        # Lock is repository-wide, so any surviving running row is interrupted.
        db.execute("UPDATE runs SET result='interrupted',ended=? WHERE result='running'",(time.time(),)); db.commit()
        if args.task.lower()=='next':
            candidates=[tid for tid,(_,m) in specs.items() if not verified(db,tid,ref=batch_ref(tid)) and dependencies_ready(db,tid,m,ref=batch_ref(tid))]
            if not candidates: raise ValueError('No unverified task with satisfied dependencies')
            tid=candidates[0]
        else: tid=args.task.upper()
        if tid not in specs: raise ValueError(f'Unknown task {tid}')
        path, meta=specs[tid]
        worktree=batch_worktree(tid)
        sessions=recent_sessions(db,tid,worktree)
        if args.sessions:
            for row in sessions: print(row['session'])
            return 0
        expected=None
        if args.resume is not None:
            ids=[r['session'] for r in sessions]
            if not ids: raise ValueError('No stored session for this task/worktree; use --continue')
            expected=ids[0] if args.resume=='task-latest' else args.resume
            if expected not in ids: raise ValueError('Session does not belong to this task/worktree')
        model=args.model or meta['codex']['model']; effort=args.effort or meta['codex']['effort']
        if not re.fullmatch(r'[A-Za-z0-9._-]+',model): raise ValueError('Invalid model')
        cmd=['codex','-a','on-request','exec','--sandbox','workspace-write','-c','sandbox_workspace_write.network_access=true','-m',model,'-c',f'model_reasoning_effort="{effort}"','--json']
        if expected: cmd+=['resume',expected]
        cmd+=['-']
        if args.dry_run:
            print('Worktree:',worktree,'| Branch:',batch_branch(tid))
            if args.publish_only:
                print(tid, 'publish exact validated HEAD (no model or validation)')
            else:
                print(tid, 'validate only (no model)' if args.validate_only else shlex.join(cmd))
                print('Preflight:',meta.get('preflight',[])); print('Validation:',meta['validation'])
                print('Commit existing changes authorized:', args.commit_existing)
            return 0
        if not dependencies_ready(db,tid,meta,ref=batch_ref(tid)):
            raise ValueError('Dependency not validated on an ancestor of the batch branch')
        if expected and not worktree.is_dir():
            raise ValueError('Stored session worktree is missing; restore it or use --continue')
        if args.publish_only and not worktree.is_dir():
            raise ValueError('Existing batch worktree required for publication retry')
        original_spec=path.read_bytes()
        ROOT=batch_worktree(tid,create=True)
        TASKS=ROOT/'tasks'
        branch=git('branch','--show-current')
        if branch != batch_branch(tid):
            raise ValueError('Worktree branch mismatch; refusing to run Codex')
        path=TASKS/path.name
        if not path.is_file() or path.read_bytes()!=original_spec:
            raise ValueError(f'Task specification differs in {ROOT}; sync the batch branch with main before retrying')
        print(f'Worktree: {ROOT} | Branch: {branch}',flush=True)
        if args.publish_only:
            return push_validated(db, tid, git('rev-parse', 'HEAD'))
        base_head = git('rev-parse', 'HEAD')
        initially_clean = clean()
        mode='validate' if args.validate_only else 'resume' if expected else 'continue' if args.continuation else 'new'
        run_id=db.execute('INSERT INTO runs(task,worktree,branch,model,effort,mode,started,session,pr) VALUES(?,?,?,?,?,?,?,?,?)',(tid,str(ROOT),branch,model,effort,mode,time.time(),expected,args.pr)).lastrowid; db.commit()
        status,rc,elapsed='blocked',2,None
        try:
            if not dependencies_ready(db,tid,meta): raise ValueError('Dependency not validated on an ancestor of HEAD')
            if not initially_clean and not args.validate_only and not args.commit_existing:
                raise ValueError('Dirty worktree; review changes and use --validate-only --commit-existing or explicit --resume/--continue --commit-existing')
            if not args.validate_only:
                if not shutil.which('codex'): raise ValueError('Codex missing')
                if not args.skip_publish_preflight and not check_publish_remote(): raise ValueError('origin/main unreachable; no Codex tokens spent')
                rc=commands(meta.get('preflight',[]))
                if rc: return rc
                assert_candidate(tid, path, original_spec, base_head)
                if initially_clean and not clean():
                    raise ValueError('Preflight modified the worktree; review changes before starting the agent')
                status='agent_failed'
                prompt=PREAMBLE+('Continue unfinished work using current files and Git history.\n\n' if expected or args.continuation else '')+path.read_text()
                rc=launch(db,run_id,cmd,prompt,expected)
                if rc: return rc
            assert_candidate(tid, path, original_spec, base_head)
            candidate_head=git('rev-parse','HEAD')
            status='validation_failed'; start=time.monotonic(); rc=commands(meta['validation']); elapsed=time.monotonic()-start
            if rc: return rc
            assert_candidate(tid, path, original_spec, base_head)
            if git('rev-parse','HEAD') != candidate_head:
                raise ValueError('Validation changed HEAD; refusing to publish')
            if not clean():
                status='needs_commit'; rc=3
                if not args.commit_existing and (args.validate_only or not initially_clean):
                    print(f'Validation passed, but worktree is dirty. Review changes, then run ./task.py {tid} --validate-only --commit-existing.',file=sys.stderr)
                    return rc
                print(f'Committing validated task changes for {tid}', flush=True)
                rc=commands([['git','add','-A','--','.'],['git','commit','-m',f'feat({tid}): {path.stem[len(tid)+1:].replace("-", " ")}']])
                if rc: return rc
                assert_candidate(tid, path, original_spec, base_head)
                if not clean():
                    rc=3; return rc
                candidate_head=git('rev-parse','HEAD')
                status='validation_failed'; start=time.monotonic()
                rc=commands(meta['validation']); elapsed+=time.monotonic()-start
                if rc: return rc
            assert_candidate(tid, path, original_spec, base_head)
            if not clean():
                status='needs_commit'; rc=3
                print('Validation modified the worktree; no validation record or push created.',file=sys.stderr)
                return rc
            head=git('rev-parse','HEAD')
            if head != candidate_head:
                raise ValueError('Validation changed HEAD; refusing to publish')
            db.execute('INSERT OR REPLACE INTO verified VALUES(?,?,?,?)',(tid,head,str(ROOT),time.time())); db.commit()
            status='validated'; rc=4
            rc=push_validated(db, tid, head)
            return rc
        except KeyboardInterrupt:
            status='interrupted'; rc=130; return rc
        finally:
            db.execute('UPDATE runs SET ended=?,result=?,exit_code=?,validation_seconds=?,head=? WHERE id=?',(time.time(),status,rc,elapsed,git('rev-parse','HEAD'),run_id)); db.commit()

if __name__=='__main__':
    try: sys.exit(main())
    except (ValueError, KeyError, OSError, subprocess.SubprocessError) as exc:
        print(f'task.py: {exc}',file=sys.stderr); sys.exit(2)
