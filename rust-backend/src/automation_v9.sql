-- SPDX-License-Identifier: GPL-3.0-or-later

CREATE TABLE automation_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);

CREATE TABLE automation_clients (
            id TEXT PRIMARY KEY, name TEXT NOT NULL, token_hash TEXT UNIQUE NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1, libraries TEXT NOT NULL,
            created_at REAL NOT NULL);

CREATE TABLE automation_directories (
            id TEXT PRIMARY KEY, client_id TEXT NOT NULL REFERENCES automation_clients(id),
            path TEXT NOT NULL, UNIQUE(client_id,path));

CREATE TABLE automation_workflows (
            id TEXT PRIMARY KEY, client_id TEXT NOT NULL REFERENCES automation_clients(id),
            project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
            budget REAL NOT NULL, sent_seconds REAL NOT NULL DEFAULT 0,
            sent_bytes INTEGER NOT NULL DEFAULT 0, cache_hits INTEGER NOT NULL DEFAULT 0,
            preview_count INTEGER NOT NULL DEFAULT 0, query_count INTEGER NOT NULL DEFAULT 0,
            query_json TEXT NOT NULL, created_at REAL NOT NULL, updated_at REAL NOT NULL);

CREATE TABLE automation_candidates (
            workflow_id TEXT NOT NULL REFERENCES automation_workflows(id) ON DELETE CASCADE,
            file_id TEXT NOT NULL, fingerprint TEXT NOT NULL,
            PRIMARY KEY(workflow_id,file_id));

CREATE TABLE automation_jobs (
            job_id TEXT PRIMARY KEY REFERENCES jobs(id) ON DELETE CASCADE,
            client_id TEXT NOT NULL REFERENCES automation_clients(id),
            workflow_id TEXT NOT NULL REFERENCES automation_workflows(id) ON DELETE CASCADE,
            request_key TEXT NOT NULL, request_hash TEXT NOT NULL,
            payload TEXT NOT NULL, result TEXT,
            UNIQUE(client_id,request_key));

CREATE TABLE automation_artifacts (
            id TEXT PRIMARY KEY, client_id TEXT NOT NULL REFERENCES automation_clients(id),
            workflow_id TEXT REFERENCES automation_workflows(id) ON DELETE SET NULL,
            cache_key TEXT UNIQUE NOT NULL, path TEXT NOT NULL, kind TEXT NOT NULL,
            sources TEXT NOT NULL, duration REAL NOT NULL, rate INTEGER NOT NULL,
            channels INTEGER NOT NULL, bits INTEGER NOT NULL, created_at REAL NOT NULL,
            accessed_at REAL NOT NULL);

CREATE INDEX idx_automation_artifact_age ON automation_artifacts(accessed_at);
