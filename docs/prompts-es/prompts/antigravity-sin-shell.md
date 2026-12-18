# Restricciones de terminal en Antigravity

[Volver al índice](../README.md) · [src/agy_member.rs](../../../crates/host/src/agy_member.rs) · `NO_SHELL_GUIDANCE`

El miembro sin acceso a la terminal recibe este prefijo en la entrega, incluso al reanudar. Deck solo [permite solicitar comandos de terminal](../../../crates/host/src/agy_member.rs#L276) a `apply-fast` y `apply-deep` en proyectos de confianza. Cada solicitud sigue sujeta a la política de permisos.

El aviso anticipa que el turno terminará. En la práctica, [Deck deniega la solicitud y sigue procesando eventos](../../../crates/host/src/agy_member.rs#L533-L540). Antigravity puede terminar el turno sin entregar un informe.

## Traducción

Política de herramientas de miembros de Antigravity. La terminal y la ejecución de comandos están desactivadas para este rol. Solicitar una herramienta de ejecución de comandos como run_command abortará el turno. Usa las herramientas permitidas de lectura y búsqueda, incluidas las herramientas MCP de Codebase Memory (CBM) cuando estén disponibles. Devuelve siempre un informe de texto, incluso si estás bloqueado. Describe qué bloqueó el trabajo.

<details>
<summary>Comparar con el original</summary>

`````text
Antigravity member tool policy: Shell and command execution are disabled for this role. Requesting a command execution tool such as run_command will abort the turn. Use allowed read and search tools, including Codebase Memory (CBM) MCP tools when available. Always return a text report, even if you are blocked. Describe what blocked the work.


`````

</details>
