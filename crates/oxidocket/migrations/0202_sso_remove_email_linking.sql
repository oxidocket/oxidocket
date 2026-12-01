-- Automatic linking by e-mail was removed (local addresses are unverified, so
-- it allowed pre-account hijacking). Drop its settings from stored provider
-- configurations; administrators link accounts explicitly instead.
UPDATE auth_providers
   SET config = jsonb_set(config, '{mapping}',
                          (config -> 'mapping') - 'link_by_email' - 'trust_email')
 WHERE jsonb_typeof(config -> 'mapping') = 'object'
   AND (config -> 'mapping' ? 'link_by_email' OR config -> 'mapping' ? 'trust_email');
