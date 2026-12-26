{{- define "canopy.name" -}}
{{- default .Chart.Name .Values.nameOverride | trunc 63 | trimSuffix "-" }}
{{- end }}

{{- define "canopy.fullname" -}}
{{- if .Values.fullnameOverride }}
{{- .Values.fullnameOverride | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- $name := default .Chart.Name .Values.nameOverride }}
{{- if contains $name .Release.Name }}
{{- .Release.Name | trunc 63 | trimSuffix "-" }}
{{- else }}
{{- printf "%s-%s" .Release.Name $name | trunc 63 | trimSuffix "-" }}
{{- end }}
{{- end }}
{{- end }}

{{- define "canopy.chart" -}}
{{- printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" | trunc 63 | trimSuffix "-" }}
{{- end }}

{{- define "canopy.labels" -}}
helm.sh/chart: {{ include "canopy.chart" . }}
{{ include "canopy.selectorLabels" . }}
{{- if .Chart.AppVersion }}
app.kubernetes.io/version: {{ .Chart.AppVersion | quote }}
{{- end }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
{{- end }}

{{- define "canopy.selectorLabels" -}}
app.kubernetes.io/name: {{ include "canopy.name" . }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end }}

{{- define "canopy.serverSelectorLabels" -}}
{{ include "canopy.selectorLabels" . }}
app.kubernetes.io/component: server
{{- end }}

{{- define "canopy.workerSelectorLabels" -}}
{{ include "canopy.selectorLabels" . }}
app.kubernetes.io/component: worker
{{- end }}

{{- define "canopy.serviceAccountName" -}}
{{- if .Values.serviceAccount.create }}
{{- default (include "canopy.fullname" .) .Values.serviceAccount.name }}
{{- else }}
{{- default "default" .Values.serviceAccount.name }}
{{- end }}
{{- end }}

{{- define "canopy.secretName" -}}
{{- if .Values.secrets.existingSecret }}
{{- .Values.secrets.existingSecret }}
{{- else }}
{{- printf "%s-secrets" (include "canopy.fullname" .) }}
{{- end }}
{{- end }}

{{- define "canopy.validateHa" -}}
{{- if ne .Values.config.eventBus.backend "redis" -}}
{{- fail "HA Kubernetes deployments require config.eventBus.backend = \"redis\"" -}}
{{- end -}}
{{- if ne .Values.config.objectStorage.backend "bucket" -}}
{{- fail "HA Kubernetes deployments require config.objectStorage.backend = \"bucket\"" -}}
{{- end -}}
{{- if or (not .Values.config.defaultPlugins.root) (kindIs "bool" .Values.config.defaultPlugins.root) -}}
{{- fail "config.defaultPlugins.root must be a valid npm package name (e.g. \"@canopy/plugin-workspace\")" -}}
{{- end -}}
{{- if not .Values.secrets.existingSecret -}}
{{- $_ := required "Set secrets.existingSecret or secrets.databaseUrl (postgres://...)" .Values.secrets.databaseUrl -}}
{{- $_ := required "Set secrets.existingSecret or secrets.redisUrl (redis://...)" .Values.secrets.redisUrl -}}
{{- end -}}
{{- end }}

{{- define "canopy.configToml" -}}
listen = {{ .Values.config.listen | quote }}
public_origin = {{ .Values.config.publicOrigin | quote }}
allow_insecure_loopback = {{ .Values.config.allowInsecureLoopback }}

[database]
migrate_on_startup = false
sweep_expired = {{ .Values.config.database.sweepExpired }}

[plugin_cache]
directory = {{ .Values.config.pluginCache.directory | quote }}
max_bytes = {{ .Values.config.pluginCache.maxBytes }}

[object_storage]
backend = "bucket"
url = {{ .Values.config.objectStorage.url | quote }}
{{- if .Values.config.objectStorage.prefix }}
prefix = {{ .Values.config.objectStorage.prefix | quote }}
{{- end }}
multipart_max_concurrency = {{ .Values.config.objectStorage.multipartMaxConcurrency }}
{{- if .Values.config.objectStorage.options }}

[object_storage.options]
{{- range $k, $v := .Values.config.objectStorage.options }}
{{ $k }} = {{ $v | quote }}
{{- end }}
{{- end }}

[event_bus]
backend = "redis"
channel_prefix = {{ .Values.config.eventBus.channelPrefix | quote }}
channel_capacity = {{ .Values.config.eventBus.channelCapacity }}

[default_plugins]
include_shipped = {{ .Values.config.defaultPlugins.includeShipped }}
{{- if .Values.config.defaultPlugins.directory }}
directory = {{ .Values.config.defaultPlugins.directory | quote }}
{{- end }}
root = {{ .Values.config.defaultPlugins.root | quote }}
{{- if .Values.config.defaultPlugins.rootConfig }}

[default_plugins.root_config]
{{- range $k, $v := .Values.config.defaultPlugins.rootConfig }}
{{ $k }} = {{ toJson $v }}
{{- end }}
{{- end }}

[worker]
enabled = false

[worker.queue]
concurrency = {{ .Values.config.workerQueue.concurrency }}
poll_interval = {{ .Values.config.workerQueue.pollInterval | quote }}
lease_duration = {{ .Values.config.workerQueue.leaseDuration | quote }}
heartbeat_interval = {{ .Values.config.workerQueue.heartbeatInterval | quote }}
{{- range .Values.config.tenants }}

[[tenants]]
slug = {{ .slug | quote }}
{{- if .rootPlugin }}
root_plugin = {{ .rootPlugin | quote }}
{{- end }}
{{- if .rootPluginConfig }}

[tenants.root_plugin_config]
{{- range $k, $v := .rootPluginConfig }}
{{ $k }} = {{ toJson $v }}
{{- end }}
{{- end }}

[tenants.auth]
type = {{ .auth.type | quote }}
{{- if eq .auth.type "oidc" }}
issuer_url = {{ .auth.issuerUrl | quote }}
client_id = {{ .auth.clientId | quote }}
client_secret = {{ .auth.clientSecret | quote }}
{{- if .auth.redirectUri }}
redirect_uri = {{ .auth.redirectUri | quote }}
{{- end }}
{{- if .auth.maxAgeSeconds }}
max_age_seconds = {{ .auth.maxAgeSeconds }}
{{- end }}
{{- end }}
{{- end }}
{{- end }}
