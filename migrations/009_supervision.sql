CREATE TABLE revision_admissions(
 task TEXT NOT NULL,spec TEXT NOT NULL,policy TEXT NOT NULL,head TEXT NOT NULL,
 PRIMARY KEY(task,spec,policy,head));
CREATE TABLE host_outcomes(
 attempt TEXT PRIMARY KEY REFERENCES attempts(id),
 execution TEXT NOT NULL REFERENCES executions(id),
 version INTEGER NOT NULL, disposition TEXT NOT NULL,
 report TEXT NOT NULL, candidate TEXT, spec TEXT NOT NULL, policy TEXT NOT NULL, initial_head TEXT NOT NULL,
 session TEXT NOT NULL, thread TEXT, turn TEXT);
CREATE TABLE queue_runs(
 id TEXT PRIMARY KEY, digest TEXT NOT NULL, project TEXT NOT NULL, started INTEGER NOT NULL,
 deadline INTEGER NOT NULL, last_seen INTEGER NOT NULL, reason TEXT NOT NULL, limits_json TEXT NOT NULL);
CREATE TABLE queue_dispatch(
 attempt TEXT PRIMARY KEY REFERENCES attempts(id), run TEXT NOT NULL REFERENCES queue_runs(id),
 execution TEXT NOT NULL REFERENCES executions(id), task TEXT NOT NULL,
 model TEXT NOT NULL, effort TEXT NOT NULL, previous TEXT, reason TEXT NOT NULL, created INTEGER NOT NULL,
 policy TEXT NOT NULL, quota TEXT, candidate TEXT);
CREATE INDEX queue_history ON queue_dispatch(run,created);
