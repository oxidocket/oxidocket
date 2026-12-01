-- Seed realistic issues for search tests and benchmarks. Spreads $1 issues
-- round-robin over every existing project, with varied summaries,
-- descriptions, priorities, labels, assignees (project members), due dates
-- and estimates. Word choices use different prime strides so combinations
-- vary like real text. Statements are separated by split markers.
INSERT INTO issues (id, project_id, number, type_id, status_id, summary, description, priority,
                    assignee_id, reporter_id, labels, due_date, estimate, rank, created_at, updated_at)
SELECT gen_random_uuid(), p.id, p.issue_seq + g.i / p.cnt + 1, p.type_id,
       p.statuses[1 + g.i % cardinality(p.statuses)],
       w.verbs[1 + (g.i * 7) % 20] || ' ' || w.nouns[1 + (g.i * 13) % 60] || ' '
           || w.problems[1 + (g.i * 17) % 30],
       'When someone opens the ' || w.nouns[1 + (g.i * 31) % 60] || ' in the '
           || w.areas[1 + (g.i * 37) % 40] || ' it ' || w.problems[1 + (g.i * 41) % 30]
           || '. Steps to reproduce: open ' || w.nouns[1 + (g.i * 43) % 60] || ', then '
           || lower(w.verbs[1 + (g.i * 47) % 20]) || ' the ' || w.nouns[1 + (g.i * 53) % 60]
           || '. Expected it to work as in release ' || (g.i % 97) || '.' || chr(10) || chr(10)
           || 'Reported by a customer on the ' || w.areas[1 + (g.i * 59) % 40] || ' team.',
       (ARRAY['lowest', 'low', 'medium', 'high', 'highest'])[1 + (g.i / 3) % 5],
       CASE WHEN g.i % 4 = 0 THEN NULL ELSE p.people[1 + (g.i / 4) % cardinality(p.people)] END,
       p.people[1 + g.i % cardinality(p.people)],
       ARRAY(SELECT DISTINCT unnest(ARRAY[w.labels[1 + (g.i * 3) % 16], w.labels[1 + (g.i * 5) % 16]])),
       CASE WHEN g.i % 3 = 0 THEN NULL ELSE current_date + (g.i % 60 - 30) END,
       CASE WHEN g.i % 5 = 0 THEN NULL ELSE ((g.i / 5) % 8)::float8 END,
       lpad((p.issue_seq + g.i / p.cnt + 1)::text, 12, '0'),
       now() - make_interval(mins => g.i),
       now() - make_interval(mins => (g.i * 7919) % 100000)
  FROM generate_series(0, $1::int - 1) AS g(i)
  JOIN (SELECT p.id, p.issue_seq,
               (row_number() OVER (ORDER BY p.key) - 1)::int AS idx,
               (count(*) OVER ())::int AS cnt,
               (SELECT t.id FROM issue_types t WHERE t.project_id = p.id
                 ORDER BY t.level <> 0, t.position LIMIT 1) AS type_id,
               ARRAY(SELECT s.id FROM statuses s WHERE s.project_id = p.id ORDER BY s.position) AS statuses,
               ARRAY(SELECT m.user_id FROM project_members m
                      WHERE m.project_id = p.id AND m.role <> 'viewer' ORDER BY m.user_id) AS people
          FROM projects p) p ON p.idx = g.i % p.cnt
 CROSS JOIN (SELECT
        ARRAY['login form', 'CSV export', 'dashboard', 'notification email', 'search box',
              'billing page', 'file upload', 'avatar picker', 'session timeout', 'webhook',
              'calendar view', 'invoice PDF', 'permission matrix', 'markdown preview',
              'keyboard shortcut', 'sidebar', 'saved filter', 'burndown report', 'Jira import',
              'audit log', 'password reset', 'two-factor prompt', 'API token', 'rate limiter',
              'kanban board', 'sprint planning', 'backlog', 'release notes', 'changelog',
              'onboarding tour', 'empty state', 'date picker', 'time tracker', 'comment editor',
              'mention popup', 'attachment viewer', 'image thumbnail', 'drag handle',
              'context menu', 'command palette', 'theme switcher', 'locale selector',
              'SSO redirect', 'LDAP sync', 'SAML assertion', 'OIDC callback', 'health check',
              'metrics endpoint', 'backup job', 'database migration', 'cache layer',
              'websocket feed', 'mobile layout', 'print stylesheet', 'accessibility audit',
              'screen reader label', 'color contrast', 'error toast', 'loading spinner',
              'pagination control'] AS nouns,
        ARRAY['Fix', 'Add', 'Improve', 'Refactor', 'Investigate', 'Remove', 'Speed up',
              'Document', 'Translate', 'Polish', 'Redesign', 'Test', 'Migrate', 'Simplify',
              'Harden', 'Deprecate', 'Rewrite', 'Debug', 'Audit', 'Restyle'] AS verbs,
        ARRAY['crashes on Safari', 'is slow for large projects', 'shows the wrong timezone',
              'loses unsaved changes', 'needs a better empty state', 'fails with a server error',
              'ignores the dark theme', 'breaks on mobile', 'times out under load',
              'is missing keyboard shortcuts', 'leaks memory after an hour',
              'renders twice on navigation', 'flickers when scrolling', 'truncates long names',
              'double-sends requests', 'drops non-ASCII characters', 'rounds totals wrongly',
              'blocks the main thread', 'misaligns in right-to-left locales',
              'returns stale data', 'ignores user permissions in exports',
              'logs sensitive headers', 'retries forever', 'deadlocks under concurrency',
              'shows a blank page offline', 'has an off-by-one in paging',
              'sorts case-sensitively', 'uses too much CPU', 'is confusing for new users',
              'needs clearer error messages'] AS problems,
        ARRAY['Billing', 'Growth', 'Platform', 'Mobile', 'Payments', 'Search', 'Identity',
              'Reporting', 'Onboarding', 'Infrastructure', 'Design System', 'Support',
              'Integrations', 'Security', 'Data', 'Notifications', 'Admin', 'Editor',
              'Analytics', 'Localization', 'Performance', 'Accessibility', 'Marketplace',
              'Compliance', 'Sales', 'Developer Experience', 'Customer Success', 'QA',
              'Documentation', 'Release', 'Storage', 'Messaging', 'Scheduling', 'Workflow',
              'Automation', 'Import', 'Export', 'Collaboration', 'Realtime', 'Settings'] AS areas,
        ARRAY['ui', 'api', 'backend', 'frontend', 'perf', 'security', 'docs', 'mobile', 'a11y',
              'i18n', 'tech-debt', 'customer', 'regression', 'flaky', 'ux', 'infra'] AS labels) w
-- split
-- About one comment per issue (0-2) for issues that have none yet.
INSERT INTO comments (id, issue_id, author_id, body, created_at, updated_at)
SELECT gen_random_uuid(), i.id, i.reporter_id,
       (ARRAY['Reproduced on staging', 'Cannot reproduce locally', 'Customer confirmed the fix',
              'Blocked on the API change', 'Needs a design review', 'Added logs to narrow it down',
              'Probably related to the cache layer', 'Moving to next sprint',
              'Pairing on this tomorrow', 'Rolled back the last deploy'])[1 + (i.number * 7 + c.n) % 10]
           || ': the ' || (ARRAY['upload', 'export', 'sidebar', 'login form', 'calendar', 'webhook',
                                 'billing page', 'search box', 'audit log', 'kanban board'])[1 + (i.number * 13 + c.n) % 10]
           || ' still ' || (ARRAY['times out', 'flickers', 'returns stale data', 'crashes', 'is slow',
                                  'loses changes', 'misaligns', 'double-sends', 'blocks', 'retries'])[1 + (i.number * 17 + c.n) % 10]
           || ' for build ' || (i.number % 97) || '.',
       i.created_at + make_interval(hours => c.n), i.created_at + make_interval(hours => c.n)
  FROM issues i
 CROSS JOIN generate_series(1, 2) AS c(n)
 WHERE (i.number + c.n) % 3 <> 0
   AND NOT EXISTS (SELECT 1 FROM comments x WHERE x.issue_id = i.id)
-- split
UPDATE issues i SET resolved_at = i.updated_at
  FROM statuses s WHERE s.id = i.status_id AND s.category = 'done' AND i.resolved_at IS NULL
-- split
UPDATE projects p SET issue_seq = COALESCE((SELECT max(number) FROM issues WHERE project_id = p.id), 0)
-- split
VACUUM ANALYZE issues, comments, projects, project_members, users
