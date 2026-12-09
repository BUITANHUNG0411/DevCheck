CREATE TABLE headless_patches (
    attempt_id INTEGER PRIMARY KEY REFERENCES headless_attempts(id),
    base TEXT NOT NULL,
    digest TEXT NOT NULL,
    patch TEXT NOT NULL CHECK (length(CAST(patch AS BLOB)) <= 1048576),
    state TEXT NOT NULL CHECK (state IN (
        'ready', 'applying', 'applied', 'rejected', 'interrupted'
    )),
    reason TEXT NOT NULL DEFAULT ''
);
