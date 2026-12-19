{{- define "typeql-server.pod" -}}
{{- $stage := .stage -}}
{{- with .root -}}
automountServiceAccountToken: false
enableServiceLinks: false
terminationGracePeriodSeconds: {{ .Values.terminationGracePeriodSeconds }}
securityContext:
  {{- include "typeql-server.podSecurityContext" . | nindent 2 }}
{{- with .Values.image.pullSecrets }}
imagePullSecrets:
  {{- range . }}
  - name: {{ . }}
  {{- end }}
{{- end }}
containers:
  - name: server
    image: "{{ .Values.image.repository }}@{{ .Values.image.digest }}"
    imagePullPolicy: IfNotPresent
    {{- if $stage }}
    args: ["--config", "/etc/typeql-server/config/config.json", "--stage-pr", {{ .Values.modelRelease.number | quote }}, {{ .Values.modelRelease.head | quote }}]
    {{- else }}
    args: ["--config", "/etc/typeql-server/config/config.json"]
    ports:
      - name: http
        containerPort: {{ .Values.server.port }}
        protocol: TCP
    {{- end }}
    env:
      {{- with .Values.modelRelease }}
      - name: TYPEQL_RELEASE_SDK
        value: {{ .sdk | quote }}
      - name: TYPEQL_RELEASE_HEAD
        value: {{ .head | quote }}
      {{- end }}
      - name: TMPDIR
        value: /tmp
      {{- if eq .Values.server.profile "snowflake" }}
      {{- include "typeql-server.snowflakeEnv" . | nindent 6 }}
      {{- else }}
      - name: TYPEQL_REFRESH_RAW
        value: {{ printf "/var/lib/typeql-raw/%s" .Values.raw.file | quote }}
      {{- end }}
      {{- if not $stage }}
      {{- range .Values.server.loaders }}
      - name: {{ .tokenEnv }}
        valueFrom:
          secretKeyRef:
            name: {{ .secret.name }}
            key: {{ .secret.key | quote }}
      {{- end }}
      {{- end }}
      {{- range .Values.env }}
      - name: {{ .name }}
        value: {{ .value | quote }}
      {{- end }}
    securityContext:
      {{- include "typeql-server.containerSecurityContext" . | nindent 6 }}
    {{- if not $stage }}
    startupProbe:
      httpGet:
        path: /livez
        port: http
      periodSeconds: 2
      failureThreshold: {{ if .Values.modelRelease }}300{{ else }}30{{ end }}
    livenessProbe:
      httpGet:
        path: /livez
        port: http
      periodSeconds: 10
      timeoutSeconds: 2
      failureThreshold: 3
    readinessProbe:
      httpGet:
        path: /readyz
        port: http
      periodSeconds: 5
      timeoutSeconds: 2
      failureThreshold: 3
    {{- end }}
    {{- with .Values.resources }}
    resources:
      {{- toYaml . | nindent 6 }}
    {{- end }}
    volumeMounts:
      - name: config
        mountPath: /etc/typeql-server/config
        readOnly: true
      {{- include "typeql-server.mounts" (dict "Values" .Values "init" false) | nindent 6 }}
      - name: tmp
        mountPath: /tmp
      {{- with .Values.extraVolumeMounts }}
      {{- toYaml . | nindent 6 }}
      {{- end }}
volumes:
  - name: config
    configMap:
      name: {{ include "typeql-server.fullname" . }}-{{ if $stage }}stage-{{ .Release.Revision }}{{ else }}config{{ end }}
  {{- include "typeql-server.volumes" (dict "Values" .Values "init" false) | nindent 2 }}
  - name: tmp
    emptyDir:
      sizeLimit: {{ .Values.tmpSizeLimit }}
  {{- with .Values.extraVolumes }}
  {{- toYaml . | nindent 2 }}
  {{- end }}
{{- with .Values.nodeSelector }}
nodeSelector:
  {{- toYaml . | nindent 2 }}
{{- end }}
{{- with .Values.tolerations }}
tolerations:
  {{- toYaml . | nindent 2 }}
{{- end }}
{{- with .Values.affinity }}
affinity:
  {{- toYaml . | nindent 2 }}
{{- end }}
{{- end }}
{{- end }}
