use codex_orchestrator::state::RepositoryState;
use rusqlite::Connection;
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "b2-legacy-import-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
    fn legacy_db(&self) -> PathBuf {
        let path = self.0.join("usage.sqlite3");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE runs(id INTEGER PRIMARY KEY,task TEXT NOT NULL,worktree TEXT NOT NULL,branch TEXT NOT NULL,model TEXT NOT NULL,effort TEXT NOT NULL,mode TEXT NOT NULL,started REAL NOT NULL,ended REAL,session TEXT,result TEXT NOT NULL DEFAULT 'running',exit_code INTEGER,validation_seconds REAL,head TEXT,pr INTEGER); CREATE TABLE turns(run_id INTEGER NOT NULL,ordinal INTEGER NOT NULL,input_tokens INTEGER,cached_input_tokens INTEGER,output_tokens INTEGER,reasoning_output_tokens INTEGER,PRIMARY KEY(run_id,ordinal)); CREATE TABLE verified(task TEXT NOT NULL,head TEXT NOT NULL,worktree TEXT NOT NULL,verified_at REAL NOT NULL,PRIMARY KEY(task,head)); INSERT INTO runs VALUES(7,'B1-0001','/old/tree','batch/b1','model-x','high','worktree',1.25,NULL,NULL,'unknown',NULL,NULL,'deadbeef',NULL); INSERT INTO turns VALUES(999,1,NULL,0,2,NULL); INSERT INTO verified VALUES('B1-0001','deadbeef','/old/tree',1.5);").unwrap();
        path
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn legacy_import_is_read_only_idempotent_and_rejects_changed_source() {
    let fixture = Fixture::new();
    let source = fixture.legacy_db();
    let before = fs::read(&source).unwrap();
    let common = fixture.0.join("git-common");
    fs::create_dir_all(&common).unwrap();
    let mut state = RepositoryState::open_common_dir(&common).unwrap();
    let first = state.import_legacy(&source).unwrap();
    assert_eq!(
        (first.runs, first.turns, first.verified, first.orphan_turns),
        (1, 1, 1, 1)
    );
    assert!(!first.already_imported);
    let second = state.import_legacy(&source).unwrap();
    assert!(second.already_imported);
    assert_eq!(first.row_digest, second.row_digest);
    let imported = state.legacy_imports().unwrap();
    assert_eq!(imported.len(), 1);
    assert_eq!(imported[0].rows["runs"][0]["started"], 1.25);
    assert!(imported[0].rows["turns"][0]["input_tokens"].is_null());
    assert_eq!(state.execution_summaries(None).unwrap().len(), 0);
    assert_eq!(fs::read(&source).unwrap(), before);

    let legacy = Connection::open(&source).unwrap();
    legacy
        .execute("UPDATE runs SET result='completed' WHERE id=7", [])
        .unwrap();
    drop(legacy);
    assert!(
        state
            .import_legacy(&source)
            .unwrap_err()
            .to_string()
            .contains("changed after import")
    );
    assert_eq!(state.legacy_imports().unwrap().len(), 1);
}
