CREATE INDEX idx_files_library_filename_category
        ON files(project_id, soundbot_filename_category(filename));
