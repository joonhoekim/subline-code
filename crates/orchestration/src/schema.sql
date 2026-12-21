CREATE TABLE tasks (
  id INTEGER PRIMARY KEY,
  root TEXT NOT NULL,
  goal TEXT NOT NULL,
  owner TEXT NOT NULL,
  files TEXT NOT NULL,
  expected TEXT NOT NULL,
  current_run INTEGER REFERENCES runs(id)
);
CREATE INDEX by_checkout ON tasks(root);
CREATE TABLE runs (
  id INTEGER PRIMARY KEY,
  task INTEGER NOT NULL REFERENCES tasks(id),
  state TEXT NOT NULL CHECK(state IN ('starting','running','review','closed','stopped')),
  ticket TEXT,
  session TEXT,
  member TEXT,
  result TEXT,
  evidence TEXT,
  decision TEXT,
  CHECK ((state='starting') = (ticket IS NOT NULL))
);
CREATE INDEX attempts ON runs(task,id);
CREATE UNIQUE INDEX one_active ON runs(task) WHERE state IN ('starting','running','review');
CREATE TABLE questions (
  id INTEGER PRIMARY KEY,
  run INTEGER NOT NULL REFERENCES runs(id),
  body TEXT NOT NULL,
  answer TEXT,
  delivered INTEGER NOT NULL DEFAULT 0,
  acknowledged INTEGER NOT NULL DEFAULT 0,
  CHECK (delivered <= (answer IS NOT NULL) AND acknowledged <= delivered)
);
CREATE INDEX inbox ON questions(run,id);
CREATE TABLE requests (
  actor TEXT NOT NULL,
  key TEXT NOT NULL,
  payload TEXT NOT NULL,
  response INTEGER NOT NULL,
  PRIMARY KEY(actor,key)
);
PRAGMA user_version=1;
