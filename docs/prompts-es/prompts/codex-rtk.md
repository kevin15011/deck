# Uso explícito de RTK en Codex

[Volver al índice](../README.md) · [src/native/mcp.rs](../../../crates/host/src/native/mcp.rs) · `prepare_external_tools`

Codex recibe esta variante al preparar herramientas externas en un proyecto de confianza con RTK activado y ejecutable disponible. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

## Traducción

RTK está habilitado. Usa explícitamente el ejecutable {:?} para los comandos de terminal compatibles a fin de comprimir su salida. No instales hooks ni alteres la configuración del ejecutor. Codebase Memory usa su índice y monitor nativos. Comprueba index_status y la cobertura antes de confiar en los resultados del grafo. Cuando no esté disponible, recurre al código fuente exacto.

<details>
<summary>Comparar con el original</summary>

`````text
RTK is enabled. Use the executable {:?} explicitly for supported shell commands to compress their output. Do not install hooks or alter runner configuration. Codebase Memory uses its native index and watcher; check index_status and coverage before relying on graph results. Use exact source fallback when unavailable.
`````

</details>
