{{/* StatefulSet names stay short enough for the pod and revision labels. */}}
{{- define "typeql-server.fullname" -}}
{{- if contains .Chart.Name .Release.Name -}}
{{- .Release.Name | trunc 52 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name .Chart.Name | trunc 52 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}

{{- define "typeql-server.selectorLabels" -}}
app.kubernetes.io/name: {{ .Chart.Name }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "typeql-server.labels" -}}
{{ include "typeql-server.selectorLabels" . }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version | replace "+" "_" }}
{{- end -}}

{{/*
Include every claim on both pods for topology-aware binding. The Snowflake
owner files stay off the writable journal. When stored on the read-only
export claim they reuse the export volume.
*/}}
{{- define "typeql-server.volumes" -}}
- name: journal
  persistentVolumeClaim:
    claimName: {{ .Values.persistence.claim | quote }}
- name: export
  persistentVolumeClaim:
    claimName: {{ .Values.export.claim | quote }}
    readOnly: {{ or .init (not .Values.server.github) }}
{{- if eq .Values.server.profile "snowflake" }}
{{- if ne .Values.snowflake.owner.claim .Values.export.claim }}
- name: owner
  persistentVolumeClaim:
    claimName: {{ .Values.snowflake.owner.claim | quote }}
    readOnly: true
{{- end }}
{{- else }}
- name: raw
  persistentVolumeClaim:
    claimName: {{ .Values.raw.claim | quote }}
    readOnly: {{ .init }}
{{- end }}
{{- end -}}

{{- define "typeql-server.ownerDir" -}}/etc/typeql-server/owner{{- end -}}

{{- define "typeql-server.mounts" -}}
- name: journal
  mountPath: /var/lib/typeql-server
- name: export
  mountPath: /etc/typeql-server/main
  readOnly: {{ or .init (not .Values.server.github) }}
{{- if eq .Values.server.profile "snowflake" }}
{{- $owner := .Values.snowflake.owner }}
- name: {{ ternary "export" "owner" (eq $owner.claim .Values.export.claim) }}
  mountPath: {{ include "typeql-server.ownerDir" . }}
  {{- with get $owner "directory" }}
  subPath: {{ . | quote }}
  {{- end }}
  readOnly: true
{{- else }}
- name: raw
  mountPath: /var/lib/typeql-raw
  readOnly: {{ .init }}
{{- end }}
{{- end -}}

{{- define "typeql-server.podSecurityContext" -}}
runAsNonRoot: true
runAsUser: 65532
runAsGroup: 65532
fsGroup: 65532
fsGroupChangePolicy: OnRootMismatch
seccompProfile:
  type: RuntimeDefault
{{- end -}}

{{- define "typeql-server.containerSecurityContext" -}}
allowPrivilegeEscalation: false
privileged: false
readOnlyRootFilesystem: true
capabilities:
  drop: ["ALL"]
{{- end -}}

{{/*
Environment of the Snowflake server and its initialization and stage Jobs.
Names that must agree with the configuration derive from it: the role is
the writer's scope role, the schema is the control schema and the registry
lies in the input schema. The connection comes only from existing Secrets.
*/}}
{{- define "typeql-server.snowflakeEnv" -}}
{{- $sf := .Values.snowflake -}}
{{- $scope := .Values.server.scope -}}
- name: TYPEQL_SERVER_SNOWFLAKE
  value: {{ $sf.mode | quote }}
- name: TYPEQL_SERVER_LOADERS
  value: {{ ternary "trusted" "guarded" (eq $sf.mode "production") | quote }}
- name: TYPEQL_REFRESH_SCOPE
  value: {{ dict "connection" $scope.connection "role" $scope.role "policy" $scope.policy | toJson | quote }}
- name: TYPEQL_REFRESH_WRITERS
  value: "serialized"
- name: TYPEQL_REFRESH_DELIVERY
  value: "coordinated"
{{- if eq $sf.mode "production" }}
- name: TYPEQL_SNOWFLAKE_OWNER
  value: "{{ include "typeql-server.ownerDir" . }}/owner.json"
- name: TYPEQL_SNOWFLAKE_VIEWS
  value: "{{ include "typeql-server.ownerDir" . }}/readback.json"
- name: TYPEQL_REFRESH_BATCHES
  value: {{ printf "%s.%s.BATCHES" $sf.input.database $sf.input.schema | quote }}
- name: SNOWFLAKE_DATABASE
  value: {{ $sf.tech.database | quote }}
- name: SNOWFLAKE_SCHEMA
  value: {{ $sf.tech.schema | quote }}
{{- else }}
- name: TYPEQL_REFRESH_BATCHES
  value: {{ printf "%s.BATCHES" $sf.source | quote }}
- name: SNOWFLAKE_DATABASE
  value: {{ $sf.database | quote }}
- name: SNOWFLAKE_SCHEMA
  value: {{ $sf.control | quote }}
{{- end }}
- name: SNOWFLAKE_ROLE
  value: {{ $scope.role | quote }}
{{- range $pair := list (list "SNOWFLAKE_ACCOUNT" "account") (list "SNOWFLAKE_USER" "user") (list "SNOWFLAKE_WAREHOUSE" "warehouse") (list "SNOWFLAKE_PRIVATE_KEY" "privateKey") (list "SNOWFLAKE_PRIVATE_KEY_PASSPHRASE" "privateKeyPassphrase") }}
{{- with get $sf.credentials (index $pair 1) }}
- name: {{ index $pair 0 }}
  valueFrom:
    secretKeyRef:
      name: {{ .name }}
      key: {{ .key | quote }}
{{- end }}
{{- end }}
{{- end -}}

{{/*
Server configuration. Paths of the journal, the export and the listener are
fixed by this chart; secrets are referenced only by environment names. For
the Snowflake profile the journal holds only the models' working files,
the authority stays in the database, and data_tests is absent.
*/}}
{{- define "typeql-server.config" -}}
{{- $s := .Values.server -}}
{{- $snowflake := eq $s.profile "snowflake" -}}
{{- $loaders := list -}}
{{- range $s.loaders -}}
{{- $loaders = append $loaders (dict "token_env" .tokenEnv "sources" .sources) -}}
{{- end -}}
{{- $host := ternary "[::]" "0.0.0.0" (eq $s.bindAddress "::") -}}
{{- $config := dict "project" $s.project "profile" $s.profile -}}
{{- $_ := set $config "scope" (dict "connection" $s.scope.connection "role" $s.scope.role "policy" $s.scope.policy) -}}
{{- $_ := set $config "read_scope" (dict "connection" $s.readScope.connection "role" $s.readScope.role "policy" $s.readScope.policy) -}}
{{- $_ := set $config "repository" (printf "/etc/typeql-server/main/%s" .Values.export.file) -}}
{{- $_ := set $config "journal" (ternary "/var/lib/typeql-server/anchor" "/var/lib/typeql-server/typeql-server.sqlite" $snowflake) -}}
{{- $_ := set $config "adapter" $s.adapter -}}
{{- $_ := set $config "listen" (printf "%s:%d" $host (int $s.port)) -}}
{{- $_ := set $config "loaders" $loaders -}}
{{- if not $snowflake -}}
{{- $_ := set $config "data_tests" $s.dataTests -}}
{{- end -}}
{{- if $s.pullRequests -}}
{{- $_ := set $config "pull_requests" $s.pullRequests -}}
{{- end -}}
{{- if $s.github -}}
{{- $_ := set $config "github" $s.github -}}
{{- end -}}
{{- if gt (int64 $s.dataTestsEvery) 0 -}}
{{- $_ := set $config "data_tests_every" (int64 $s.dataTestsEvery) -}}
{{- end -}}
{{- if $snowflake -}}
{{- $sf := .Values.snowflake -}}
{{- $slots := list -}}
{{- range $sf.slots -}}
{{- if eq $sf.mode "production" -}}
{{- $slots = append $slots (dict "input" $sf.input "tech" $sf.tech "models" $sf.models "slot" .) -}}
{{- else -}}
{{- $slot := dict "database" $sf.database "control" $sf.control "source" $sf.source "writer" .writer "reader" .reader "runs_schema" nil -}}
{{- with get . "runsSchema" -}}
{{- $_ := set $slot "runs_schema" . -}}
{{- end -}}
{{- $slots = append $slots $slot -}}
{{- end -}}
{{- end -}}
{{- $_ := set $config "snowflake_owner" (printf "%s/owner.json" (include "typeql-server.ownerDir" .)) -}}
{{- $_ := set $config "snowflake" $slots -}}
{{- if get $sf "publishQueue" -}}
{{- $_ := set $config "snowflake_queue" true -}}
{{- end -}}
{{- end -}}
{{- toPrettyJson $config -}}
{{- end -}}

{{/*
Checks the schema cannot express. The reader and the writer have different
roles, every environment variable has one source, and extra mounts stay out
of the directories the chart owns.
*/}}
{{- define "typeql-server.validate" -}}
{{- $s := .Values.server -}}
{{- $claims := list .Values.persistence.claim .Values.export.claim .Values.raw.claim -}}
{{- $volumes := list "config" "journal" "export" "raw" "tmp" -}}
{{- $snowflake := eq $s.profile "snowflake" -}}
{{- if $snowflake -}}
{{- include "typeql-server.validateSnowflake" . -}}
{{- $claims = list .Values.persistence.claim .Values.export.claim .Values.snowflake.owner.claim -}}
{{- $volumes = list "config" "journal" "export" "owner" "tmp" -}}
{{- else if ne (len (uniq $claims)) 3 -}}
{{- fail "persistence, export and raw require three distinct claims" -}}
{{- end -}}
{{- if eq $s.readScope.role $s.scope.role -}}
{{- fail "server.readScope.role must differ from server.scope.role: the reader never shares the writer's role" -}}
{{- end -}}
{{- if $s.github -}}
{{- if $s.pullRequests -}}
{{- fail "server.github and server.pullRequests are mutually exclusive" -}}
{{- end -}}
{{- if and $snowflake (eq .Values.snowflake.owner.claim .Values.export.claim) -}}
{{- fail "server.github requires an export claim separate from the Snowflake owner" -}}
{{- end -}}
{{- range $setting := list $s.github.project_tests $s.github.private_key -}}
{{- if or (ne $setting (clean $setting)) (hasPrefix "/etc/typeql-server/" $setting) (hasPrefix "/var/lib/typeql-server/" $setting) (hasPrefix "/var/lib/typeql-raw/" $setting) (hasPrefix "/tmp/" $setting) -}}
{{- fail "server.github requires the key and project tests outside writable paths" -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- if $s.pullRequests -}}
{{- $path := clean $s.pullRequests -}}
{{- if or (ne $path $s.pullRequests) (hasPrefix "/etc/typeql-server/" $path) (hasPrefix "/var/lib/typeql-server/" $path) (hasPrefix "/var/lib/typeql-raw/" $path) (hasPrefix "/tmp/" $path) -}}
{{- fail "server.pullRequests: use a trusted executable outside writable directories and the project export" -}}
{{- end -}}
{{- end -}}
{{- $env := dict "TMPDIR" "the chart" "TYPEQL_REFRESH_RAW" "the chart" -}}
{{- range list "TYPEQL_RELEASE_SDK" "TYPEQL_RELEASE_HEAD" "TYPEQL_REFRESH_SQLITE" "TYPEQL_REFRESH_SCOPE" "TYPEQL_SERVER_JOURNAL" "TYPEQL_SERVER_TICKET" -}}
{{- $_ := set $env . "the server for each adapter process" -}}
{{- end -}}
{{- if $snowflake -}}
{{- if eq .Values.snowflake.mode "production" -}}
{{- $_ := set $env "TYPEQL_SNOWFLAKE_OWNER" "the Snowflake profile" -}}
{{- $_ := set $env "TYPEQL_SNOWFLAKE_VIEWS" "the Snowflake profile" -}}
{{- end -}}
{{- range list "TYPEQL_SERVER_SNOWFLAKE" "TYPEQL_SERVER_LOADERS" "TYPEQL_REFRESH_SCOPE" "TYPEQL_REFRESH_WRITERS" "TYPEQL_REFRESH_DELIVERY" "TYPEQL_REFRESH_BATCHES" "SNOWFLAKE_ACCOUNT" "SNOWFLAKE_DATABASE" "SNOWFLAKE_SCHEMA" "SNOWFLAKE_ROLE" "SNOWFLAKE_USER" "SNOWFLAKE_WAREHOUSE" "SNOWFLAKE_PRIVATE_KEY" "SNOWFLAKE_PRIVATE_KEY_PASSPHRASE" -}}
{{- $_ := set $env . "the Snowflake profile" -}}
{{- end -}}
{{- end -}}
{{- range $s.loaders -}}
{{- if hasKey $env .tokenEnv -}}
{{- fail (printf "server.loaders: tokenEnv %s is already set by %s" .tokenEnv (get $env .tokenEnv)) -}}
{{- end -}}
{{- $_ := set $env .tokenEnv "server.loaders" -}}
{{- end -}}
{{- range .Values.env -}}
{{- if hasKey $env .name -}}
{{- fail (printf "env: %s is already set by %s" .name (get $env .name)) -}}
{{- end -}}
{{- $_ := set $env .name "env" -}}
{{- end -}}
{{- range .Values.extraVolumes -}}
{{- if or (has .name $volumes) (has (dig "persistentVolumeClaim" "claimName" "" .) $claims) -}}
{{- fail "extraVolumes: cannot reuse a chart volume or claim" -}}
{{- end -}}
{{- end -}}
{{- range .Values.extraVolumeMounts -}}
{{- $path := clean (toString .mountPath) -}}
{{- range list "/var/lib/typeql-server" "/var/lib/typeql-raw" "/etc/typeql-server" "/opt/typeql" "/tmp" -}}
{{- if or (eq $path "/") (eq $path .) (hasPrefix (printf "%s/" .) $path) (hasPrefix (printf "%s/" $path) .) -}}
{{- fail (printf "extraVolumeMounts: %s overlaps %s, which the chart owns" $path .) -}}
{{- end -}}
{{- end -}}
{{- if has .name $volumes -}}
{{- fail "extraVolumeMounts: cannot reuse a chart volume" -}}
{{- end -}}
{{- end -}}
{{- end -}}

{{/*
The owner attestation is always read-only. Production shares one physical
schema across versioned tables. Test installations keep their legacy slots.
*/}}
{{- define "typeql-server.validateSnowflake" -}}
{{- $sf := get .Values "snowflake" -}}
{{- if not $sf -}}
{{- fail "server.profile snowflake needs a snowflake block and an explicit mode" -}}
{{- end -}}
{{- if not (has $sf.mode (list "test" "production")) -}}
{{- fail "snowflake.mode must be test or production" -}}
{{- end -}}
{{- if eq .Values.persistence.claim .Values.export.claim -}}
{{- fail "persistence and export require distinct claims" -}}
{{- end -}}
{{- $owner := $sf.owner -}}
{{- $directory := toString (get $owner "directory") -}}
{{- if eq $owner.claim .Values.persistence.claim -}}
{{- fail "snowflake.owner.claim: keep owner.json off the writable journal claim" -}}
{{- end -}}
{{- if eq $owner.claim .Values.export.claim -}}
{{- if not $directory -}}
{{- fail "snowflake.owner.directory: name a directory outside the exported trees when owner.claim is the export claim" -}}
{{- end -}}
{{- if regexMatch "^[0-9a-f]{64}$" $directory -}}
{{- fail "snowflake.owner.directory: an exported tree cannot hold owner.json" -}}
{{- end -}}
{{- end -}}
{{- $schemas := list -}}
{{- if eq $sf.mode "production" -}}
{{- range $address := list $sf.input $sf.models $sf.tech -}}
{{- if or (eq $address.schema "INFORMATION_SCHEMA") (eq $address.database "INFORMATION_SCHEMA") -}}
{{- fail "snowflake.mode production requires non-system addresses" -}}
{{- end -}}
{{- $schemas = append $schemas (printf "%s.%s" $address.database $address.schema) -}}
{{- end -}}
{{- else -}}
{{- $schemas = list $sf.control $sf.source -}}
{{- range $sf.slots -}}
{{- $schemas = append $schemas .writer -}}
{{- $schemas = append $schemas .reader -}}
{{- with get . "runsSchema" -}}
{{- $schemas = append $schemas . -}}
{{- end -}}
{{- end -}}
{{- end -}}
{{- if ne (len (uniq $schemas)) (len $schemas) -}}
{{- fail "snowflake: fully qualified input, models and technical or slot schemas must be distinct" -}}
{{- end -}}
{{- end -}}
