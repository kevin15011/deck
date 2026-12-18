# Composición de las instrucciones de OpenCode

[Volver al índice](../README.md) · [src/connected_opencode/runtime.rs](../../../crates/host/src/connected_opencode/runtime.rs) · `launch_config`

Al preparar el agente principal, OpenCode recibe estos bloques tanto para Lead como para el miembro seleccionado. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

## Traducción

~~~text
{}

{}

{HELPER_LIMITS}
~~~

1. El rol canónico con la [guía de habilidades](habilidades.md).
2. La [política de continuidad](continuidad.md).
3. Los [límites de las herramientas](opencode-limites.md).

Puede añadirse el [sufijo de RTK](opencode-rtk.md). El mensaje del turno contiene la [entrada de Lead](opencode-entrada.md) o la [entrega al miembro](entrega.md).

<details>
<summary>Comparar con el original</summary>

`````text
{}

{}

{HELPER_LIMITS}
`````

</details>
