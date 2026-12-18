# Reescritura de comandos verificada

[Volver al índice](../README.md) · [src/native/prepare.rs](../../../crates/host/src/native/prepare.rs) · `prepare_thread_params`

El rol conectado de Codex recibe esta nota si tiene configurado el evento preToolUse. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

## Traducción

Se ha configurado un hook nativo PreToolUse verificado. RTK puede reescribir comandos Bash compatibles. Cuando la reescritura no esté disponible o no sea compatible, se conservan el comando nativo original y su política de permisos.

<details>
<summary>Comparar con el original</summary>

`````text
Verified native PreToolUse hook configured. RTK may rewrite supported Bash commands; unavailable or unsupported rewrites keep the original native command and its permission policy.
`````

</details>
