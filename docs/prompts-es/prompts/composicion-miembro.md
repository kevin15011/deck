# Composición del rol de especialista

[Volver al índice](../README.md) · [src/native/member.rs](../../../crates/host/src/native/member.rs) · `start_member_at`

Codex, [Claude Code](../../../crates/host/src/claude_member.rs) (run) y [Antigravity](../../../crates/host/src/agy_member.rs) (instructions) usan esta misma plantilla al preparar el rol de un miembro. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

## Traducción

~~~text
{}

{}
~~~

El primer bloque contiene el rol canónico y la [guía de habilidades](habilidades.md). El segundo contiene la [política de orientación](politica-miembro.md). La [asignación activa](entrega.md) se envía aparte.

- [Codex](codex-composicion.md) añade las notas de capacidades y del hook.
- Claude añade según corresponda la guía de [Bash](claude-bash.md) o el aviso de [Bash no disponible](claude-sin-bash.md).
- Antigravity puede anteponer a la asignación los avisos de [terminal desactivada](antigravity-sin-shell.md) y [rutas](antigravity-rutas.md).
- [OpenCode](opencode-composicion.md) usa su propia composición.

<details>
<summary>Comparar con el original</summary>

`````text
{}

{}
`````

</details>
