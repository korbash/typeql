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

{{/* Include all three PVCs on both pods for topology-aware binding. */}}
{{- define "typeql-server.volumes" -}}
- name: journal
  persistentVolumeClaim:
    claimName: {{ .Values.persistence.claim | quote }}
- name: export
  persistentVolumeClaim:
    claimName: {{ .Values.export.claim | quote }}
    readOnly: true
- name: raw
  persistentVolumeClaim:
    claimName: {{ .Values.raw.claim | quote }}
    readOnly: {{ .init }}
{{- end -}}

{{- define "typeql-server.mounts" -}}
- name: journal
  mountPath: /var/lib/typeql-server
- name: export
  mountPath: /etc/typeql-server/main
  readOnly: true
- name: raw
  mountPath: /var/lib/typeql-raw
  readOnly: {{ .init }}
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
Server configuration. Paths of the journal, the export and the listener are
fixed by this chart; secrets are referenced only by environment names.
*/}}
{{- define "typeql-server.config" -}}
{{- $s := .Values.server -}}
{{- $loaders := list -}}
{{- range $s.loaders -}}
{{- $loaders = append $loaders (dict "token_env" .tokenEnv "sources" .sources) -}}
{{- end -}}
{{- $host := ternary "[::]" "0.0.0.0" (eq $s.bindAddress "::") -}}
{{- $config := dict "project" $s.project "profile" $s.profile -}}
{{- $_ := set $config "scope" (dict "connection" $s.scope.connection "role" $s.scope.role "policy" $s.scope.policy) -}}
{{- $_ := set $config "read_scope" (dict "connection" $s.readScope.connection "role" $s.readScope.role "policy" $s.readScope.policy) -}}
{{- $_ := set $config "repository" (printf "/etc/typeql-server/main/%s" .Values.export.file) -}}
{{- $_ := set $config "journal" "/var/lib/typeql-server/typeql-server.sqlite" -}}
{{- $_ := set $config "adapter" $s.adapter -}}
{{- $_ := set $config "listen" (printf "%s:%d" $host (int $s.port)) -}}
{{- $_ := set $config "loaders" $loaders -}}
{{- $_ := set $config "data_tests" $s.dataTests -}}
{{- if $s.pullRequests -}}
{{- $_ := set $config "pull_requests" $s.pullRequests -}}
{{- end -}}
{{- if gt (int64 $s.dataTestsEvery) 0 -}}
{{- $_ := set $config "data_tests_every" (int64 $s.dataTestsEvery) -}}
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
{{- if ne (len (uniq $claims)) 3 -}}
{{- fail "persistence, export and raw require three distinct claims" -}}
{{- end -}}
{{- if eq $s.readScope.role $s.scope.role -}}
{{- fail "server.readScope.role must differ from server.scope.role: the reader never shares the writer's role" -}}
{{- end -}}
{{- if $s.pullRequests -}}
{{- $path := clean $s.pullRequests -}}
{{- if or (ne $path $s.pullRequests) (hasPrefix "/etc/typeql-server/" $path) (hasPrefix "/var/lib/typeql-server/" $path) (hasPrefix "/var/lib/typeql-raw/" $path) (hasPrefix "/tmp/" $path) -}}
{{- fail "server.pullRequests: use a trusted executable outside writable directories and the project export" -}}
{{- end -}}
{{- end -}}
{{- $env := dict "TMPDIR" "the chart" "TYPEQL_REFRESH_RAW" "the chart" -}}
{{- range list "TYPEQL_REFRESH_SQLITE" "TYPEQL_REFRESH_SCOPE" "TYPEQL_SERVER_JOURNAL" "TYPEQL_SERVER_TICKET" -}}
{{- $_ := set $env . "the server for each adapter process" -}}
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
{{- if or (has .name (list "config" "journal" "export" "raw" "tmp")) (has (dig "persistentVolumeClaim" "claimName" "" .) $claims) -}}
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
{{- if has .name (list "config" "journal" "export" "raw" "tmp") -}}
{{- fail "extraVolumeMounts: cannot reuse a chart volume" -}}
{{- end -}}
{{- end -}}
{{- end -}}
