-- Optional writer extension. Absence of a row never grants delivery authority.
CREATE TABLE IF NOT EXISTS bot_result_outbox (
    task TEXT PRIMARY KEY REFERENCES bot_tasks(id) ON DELETE CASCADE,
    scope TEXT NOT NULL,
    phase TEXT NOT NULL CHECK (phase IN ('armed','pending','dispatching','accepted','retired','uncertain','rejected')),
    operation TEXT UNIQUE,
    retirement TEXT CHECK (retirement IN ('stop_all','binding_ended','project_changed','restart','unknown_outcome')),
    CHECK ((operation IS NULL) = (phase IN ('armed','pending','retired')))
) STRICT;
CREATE INDEX IF NOT EXISTS bot_result_scope ON bot_result_outbox(scope, phase);

CREATE TABLE IF NOT EXISTS bot_prior_success (
    task TEXT PRIMARY KEY REFERENCES bot_tasks(id) ON DELETE CASCADE,
    dispatch TEXT NOT NULL,
    run TEXT NOT NULL,
    summary TEXT NOT NULL CHECK (length(CAST(summary AS BLOB)) <= 4096)
) STRICT;
