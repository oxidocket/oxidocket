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

{{/* The chart-managed Secret must exist before the pre-install migration
     hook runs, so in that case it is itself a (lower-weight) hook. */}}
{{- define "oxidocket.secretIsHook" -}}
{{- if and (not .Values.secrets.existingSecret) (eq (include "oxidocket.migrationsMode" .) "job") -}}true{{- end -}}
{{- end -}}

{{- define "oxidocket.postgresqlName" -}}
{{- printf "%s-postgresql" (include "oxidocket.fullname" .) | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{- define "oxidocket.redisName" -}}
{{- printf "%s-redis" (include "oxidocket.fullname" .) | trunc 63 | trimSuffix "-" -}}
{{- end -}}

{{/* A previously generated value from the live Secret, else a new random one.
     Usage: include "oxidocket.persistedRandom" (list $ "key" 48) */}}
{{- define "oxidocket.persistedRandom" -}}
{{- $root := index . 0 -}}
{{- $key := index . 1 -}}
{{- $existing := lookup "v1" "Secret" $root.Release.Namespace (include "oxidocket.fullname" $root) -}}
{{- if and $existing (hasKey $existing.data $key) -}}
{{- index $existing.data $key | b64dec -}}
{{- else -}}
{{- randAlphaNum (index . 2) -}}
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
{{ include "oxidocket.secretEnv" (dict "name" "OXIDOCKET_SECRET_KEY" "secret" $secret "key" $keys.secretKey "optional" true) }}
- name: OXIDOCKET_LOG_FORMAT
  value: {{ .Values.config.logFormat | quote }}
{{- with .Values.config.logLevel }}
- name: RUST_LOG
  value: {{ . | quote }}
{{- end }}
{{- end -}}

