-- What the texts of pages and tickets link to, and the pages people viewed.

-- One row per text and thing it mentions, kept by `crate::text_links` on every
-- save. The target is what the text says, not a foreign key: it may not exist
-- yet, be gone, or be hidden from whoever reads the list. It is looked up, and
-- access to both ends checked, when the list is read.
CREATE TABLE text_links (
    -- The project of the text: a copy, so that a list only ever looks at texts
    -- in projects its reader can see. It follows a page that moves.
    project_id  uuid NOT NULL,
    -- Whose text it is: a page's body, a ticket's description, or a comment.
    page_id     uuid REFERENCES pages (id) ON DELETE CASCADE,
    issue_id    uuid REFERENCES issues (id) ON DELETE CASCADE,
    comment_id  uuid REFERENCES comments (id) ON DELETE CASCADE,
    -- `/p/<short id>`, or the key of a ticket (`OXI-42`).
    to_page     text,
    to_key      text,
    to_number   bigint,
    CONSTRAINT text_links_from_one_text CHECK (num_nonnulls(page_id, issue_id, comment_id) = 1),
    CONSTRAINT text_links_to_one_thing
        CHECK ((to_page IS NULL) <> (to_key IS NULL) AND (to_key IS NULL) = (to_number IS NULL)),
    CONSTRAINT text_links_key
        UNIQUE NULLS NOT DISTINCT (page_id, issue_id, comment_id, to_page, to_key, to_number)
);
CREATE INDEX text_links_issue_idx ON text_links (issue_id) WHERE issue_id IS NOT NULL;
CREATE INDEX text_links_comment_idx ON text_links (comment_id) WHERE comment_id IS NOT NULL;
CREATE INDEX text_links_to_page_idx ON text_links (to_page, project_id) WHERE to_page IS NOT NULL;
CREATE INDEX text_links_to_issue_idx ON text_links (to_key, to_number, project_id) WHERE to_key IS NOT NULL;

-- The words of a page's title and text, for the search
-- (`crate::search::words`). A table of its own, written only when a text is
-- saved: moving, ranking or trashing a page does not write its text again.
--
-- No index, on purpose: its lists would hold the pages of every project, so the
-- time of a search would tell of hidden ones (`crate::search::guard`).
CREATE TABLE page_words (
    page_id     uuid PRIMARY KEY REFERENCES pages (id) ON DELETE CASCADE,
    words       tsvector NOT NULL,
    -- What does not fit: a tsvector holds up to 1 MB.
    more        tsvector[] NOT NULL DEFAULT '{}'
);

-- As recent_issues (0602), for pages.
CREATE TABLE recent_pages (
    user_id     uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    page_id     uuid NOT NULL REFERENCES pages (id) ON DELETE CASCADE,
    viewed_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, page_id)
);
CREATE INDEX recent_pages_user_idx ON recent_pages (user_id, viewed_at DESC);
CREATE INDEX recent_pages_page_idx ON recent_pages (page_id);
