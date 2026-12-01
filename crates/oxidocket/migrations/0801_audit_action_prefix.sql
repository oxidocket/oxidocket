-- Audit browser: action prefix filters (`?action=user.`) are range scans on
-- this index (`action ~>=~ $prefix AND action ~<~ $next`), and the facet
-- counts read it without touching the table.
CREATE INDEX audit_log_action_prefix_idx ON audit_log (action text_pattern_ops);
