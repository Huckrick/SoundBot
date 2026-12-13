CREATE TABLE library_tag_folders (
        project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
        id TEXT NOT NULL,
        name TEXT NOT NULL,
        name_key TEXT NOT NULL,
        PRIMARY KEY(project_id, id),
        UNIQUE(project_id, name_key)
    );

CREATE TABLE library_tag_folder_tags (
        project_id TEXT NOT NULL,
        tag TEXT NOT NULL,
        folder_id TEXT NOT NULL,
        PRIMARY KEY(project_id, tag),
        FOREIGN KEY(project_id, folder_id) REFERENCES library_tag_folders(project_id, id) ON DELETE CASCADE
    );

CREATE INDEX idx_library_tag_folder ON library_tag_folder_tags(project_id, folder_id);
