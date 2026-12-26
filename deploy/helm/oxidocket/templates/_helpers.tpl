{{/* SPDX-License-Identifier: MPL-2.0 */ -}}
{{/* Names ---------------------------------------------------------------- */}}

{{- define "oxidocket.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "oxidocket.fullname" -}}
{{- if .Values.fullnameOverride -}}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- $name := default .Chart.Name .Values.nameOverride -}}
{{- if contains $name .Release.Name -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{- define "oxidocket.serviceAccountName" -}}
{{- if .Values.serviceAccount.create -}}
{{- default (include "oxidocket.fullname" .) .Values.serviceAccount.name -}}
{{- else -}}
{{- default "default" .Values.serviceAccount.name -}}
{{- end -}}
{{- end -}}

{{/* Labels --------------------------------------------------------------- */}}

{{- define "oxidocket.selectorLabels" -}}
app.kubernetes.io/name: {{ include "oxidocket.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "oxidocket.labels" -}}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" | trunc 63 | trimSuffix "-" }}
{{ include "oxidocket.selectorLabels" . }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
app.kubernetes.io/part-of: oxidocket
{{- end -}}

{{/* Settings derived from values ----------------------------------------- */}}

{{- define "oxidocket.image" -}}
{{- if .Values.image.digest -}}
{{- printf "%s@%s" .Values.image.repository .Values.image.digest -}}
{{- else -}}
{{- printf "%s:%s" .Values.image.repository (default .Chart.AppVersion .Values.image.tag) -}}
{{- end -}}
{{- end -}}

{{/* `job` or `app`. Hooks run before chart resources exist, so the bundled
     database forces in-app migrations. */}}
{{- define "oxidocket.migrationsMode" -}}
{{- if .Values.postgresql.enabled -}}app{{- else -}}{{ .Values.migrations.mode }}{{- end -}}
{{- end -}}

{{/* Revision-suffixed so `kubectl apply` of rendered manifests never hits an immutable Job. */}}
{{- define "oxidocket.migrationJobName" -}}
{{- printf "%s-migrate-%d" (include "oxidocket.fullname" .) .Release.Revision | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{/* Explicit config.trustedProxyHops wins; otherwise 1 behind the chart's Ingress, else 0. */}}
{{- define "oxidocket.trustedProxyHops" -}}
{{- if kindIs "invalid" .Values.config.trustedProxyHops -}}
{{- ternary 1 0 .Values.ingress.enabled -}}
{{- else -}}
{{- .Values.config.trustedProxyHops -}}
{{- end -}}
{{- end -}}

{{- define "oxidocket.secretName" -}}
{{- default (include "oxidocket.fullname" .) .Values.secrets.existingSecret -}}
{{- end -}}

{{- define "oxidocket.postgresqlName" -}}
{{- printf "%s-postgresql" (include "oxidocket.fullname" .) | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "oxidocket.redisName" -}}
{{- printf "%s-redis" (include "oxidocket.fullname" .) | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "oxidocket.converterName" -}}
{{- printf "%s-converter" (include "oxidocket.fullname" .) | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{/* Where the converter is, or "". */}}
{{- define "oxidocket.converterUrl" -}}
{{- if .Values.converter.enabled -}}
{{- printf "http://%s:3000" (include "oxidocket.converterName" .) -}}
{{- else -}}
{{- .Values.converter.url -}}
{{- end -}}
{{- end -}}

{{/* A value previously stored in the live Secret, or "" (always "" under
     `helm template`). Usage: include "oxidocket.storedValue" (list $ "secret-name" "key") */}}
{{- define "oxidocket.storedValue" -}}
{{- $root := index . 0 -}}
{{- $existing := lookup "v1" "Secret" $root.Release.Namespace (index . 1) -}}
{{- if and $existing $existing.data (hasKey $existing.data (index . 2)) -}}
{{- index $existing.data (index . 2) | b64dec -}}
{{- end -}}
{{- end -}}

{{/* OXIDOCKET_SECRET_KEY must be 32 random bytes, base64 (44 chars). Chart
     0.1.0 generated 64 alphanumerics, which the server rejects; stop the
     upgrade before pods crash-loop. */}}
{{- define "oxidocket.secretKeyFormat" -}}^[A-Za-z0-9+/]{43}=$
{{- end -}}

{{- define "oxidocket.checkStoredSecretKey" -}}
{{- if .Values.secrets.existingSecret -}}
{{- $existing := lookup "v1" "Secret" .Release.Namespace .Values.secrets.existingSecret -}}
{{- if and $existing $existing.data (not (hasKey $existing.data .Values.secrets.keys.secretKey)) -}}
{{- fail (printf "\n\nSecret %q has no %q key. OXIDOCKET_SECRET_KEY is required: it encrypts email addresses and stored secrets, and the server will not start without it.\nAdd one generated with  openssl rand -base64 32  (keep it with your database backups). See docs/operations.md.\n" .Values.secrets.existingSecret .Values.secrets.keys.secretKey) -}}
{{- end -}}
{{- end -}}
{{- if or .Values.secrets.existingSecret (not .Values.secrets.secretKey) -}}
{{- $secret := include "oxidocket.secretName" . -}}
{{- $stored := include "oxidocket.storedValue" (list . $secret .Values.secrets.keys.secretKey) -}}
{{- if and $stored (not (regexMatch (include "oxidocket.secretKeyFormat" .) $stored)) -}}
{{- $fix := "re-run with  --set secrets.secretKey=\"$(openssl rand -base64 32)\"" -}}
{{- if .Values.secrets.existingSecret -}}
{{- $fix = printf "store a new value under key %q in Secret %q, generated with  openssl rand -base64 32" .Values.secrets.keys.secretKey $secret -}}
{{- end -}}
{{- fail (printf "\n\nSecret %q holds an invalid OXIDOCKET_SECRET_KEY: it must be 32 random bytes, base64-encoded (44 characters).\nChart 0.1.0 generated an incompatible value that the server never accepted, so nothing is encrypted with it.\nTo fix: %s\nSee docs/operations.md (OXIDOCKET_SECRET_KEY).\n" $secret $fix) -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{/* Shared pod pieces (app Deployment and migration Job) -------------- */}}

{{- define "oxidocket.secretEnv" -}}
- name: {{ .name }}
  valueFrom:
    secretKeyRef:
      name: {{ .secret }}
      key: {{ .key }}
      {{- if .optional }}
      optional: true
      {{- end }}
{{- end -}}

{{- define "oxidocket.env" -}}
{{- $secret := include "oxidocket.secretName" . -}}
{{- $keys := .Values.secrets.keys -}}
{{ include "oxidocket.secretEnv" (dict "name" "OXIDOCKET_DATABASE_URL" "secret" $secret "key" $keys.databaseUrl) }}
{{ include "oxidocket.secretEnv" (dict "name" "OXIDOCKET_SECRET_KEY" "secret" $secret "key" $keys.secretKey) }}
- name: OXIDOCKET_LOG_FORMAT
  value: {{ .Values.config.logFormat | quote }}
{{- with .Values.config.logLevel }}
- name: RUST_LOG
  value: {{ . | quote }}
{{- end }}
{{- end -}}

