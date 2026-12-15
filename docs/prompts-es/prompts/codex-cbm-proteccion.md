# Control de vigencia del grafo

[Volver al índice](../README.md) · [src/native/mcp.rs](../../../crates/host/src/native/mcp.rs) · `prepare_managed_codebase`

Codex recibe esta explicación al preparar el índice gestionado con verificación autenticada. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

## Traducción

El servicio codebase-memory gestionado usa un control autenticado de vigencia. El anfitrión actualiza un índice existente de identidad verificada fuera de la admisión del turno. Los grafos desconocidos, obsoletos, en actualización o fallidos indican explícitamente que se recurra al código fuente. Los índices ausentes requieren preparación autorizada por separado. Las etiquetas del monitor no certifican la vigencia.

<details>
<summary>Comparar con el original</summary>

`````text
Managed codebase-memory uses an authenticated freshness guard. The host refreshes an identity-verified existing index off turn admission. Unknown/stale/updating/failed graphs return explicit source fallback. Missing indexes require separate authorized preparation; watcher labels do not certify freshness.
`````

</details>
