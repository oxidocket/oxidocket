// SPDX-License-Identifier: MPL-2.0

// Self-registration helpers: the allowed-domains rule, checked early so the
// form can say so before submitting (the server decides; it also handles
// internationalised domain names).

/** Does `email` match the allow-list (`acme.com`, or `*.acme.com` for subdomains)? */
export function emailAllowed(email, domains) {
  if (!domains?.length) return true;
  const at = String(email ?? '').lastIndexOf('@');
  if (at < 1) return false;
  const domain = email.slice(at + 1).toLowerCase();
  return domains.some((entry) => {
    const e = entry.toLowerCase();
    if (!e.startsWith('*.')) return domain === e;
    const parent = e.slice(1); // ".acme.com"
    return domain.endsWith(parent) && domain.length > parent.length;
  });
}

/** "acme.com or any subdomain of example.org" */
export function domainsPhrase(domains) {
  const parts = domains.map((d) => (d.startsWith('*.') ? `any subdomain of ${d.slice(2)}` : d));
  return parts.length <= 1 ? (parts[0] ?? '') : `${parts.slice(0, -1).join(', ')} or ${parts.at(-1)}`;
}
