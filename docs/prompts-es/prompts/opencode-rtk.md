# Uso explícito de RTK en OpenCode

[Volver al índice](../README.md) · [src/connected_opencode/execution.rs](../../../crates/host/src/connected_opencode/execution.rs) · `execute`

El agente recibe este sufijo con proyecto de confianza, RTK habilitado y ejecutable presente. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

## Traducción

{prompt}<br>
RTK está habilitado. Usa {:?} explícitamente para los comandos de terminal compatibles. No instales hooks ni cambies la configuración del ejecutor nativo.

<details>
<summary>Comparar con el original</summary>

`````text
{prompt}
RTK is enabled. Use {:?} explicitly for supported shell commands. Do not install hooks or change native runner configuration.
`````

</details>
