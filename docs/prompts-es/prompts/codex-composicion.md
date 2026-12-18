# Composición de las instrucciones de Codex

[Volver al índice](../README.md) · [src/native/prepare.rs](../../../crates/host/src/native/prepare.rs) · `prepare_thread_params`

Al preparar el hilo, Codex recibe las instrucciones elegidas, la nota de capacidad y la nota del hook, en ese orden. La [investigación acotada](investigador-codex.md) sustituye esta plantilla. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

## Traducción

~~~text
{instructions}

{}
{hook_note}
~~~

- Para Lead conectado, [configure_native_run](../../../crates/host/src/native/startup.rs) combina el [rol](../roles/lead.md), la [guía de habilidades](habilidades.md), la [continuidad](continuidad.md) y los [miembros](miembros.md). Para los [especialistas](composicion-miembro.md) cambia el bloque de instrucciones.
- El marcador vacío contiene la nota disponible de [herramientas externas](codex-externas.md), [RTK](codex-rtk.md) o del grafo gestionado según la configuración. Puede añadirse el aviso de [Context Mode](codex-contexto.md).
- En una sesión conectada se indica si la reescritura está [verificada](codex-hook.md) o [sin verificar](codex-sin-hook.md). En los demás modos el último marcador queda vacío.
- El [mensaje del turno](codex-entrada.md) viaja por separado.

<details>
<summary>Comparar con el original</summary>

`````text
{instructions}

{}
{hook_note}
`````

</details>
