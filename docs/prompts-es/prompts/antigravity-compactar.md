# Compactación automática en Antigravity

[Volver al índice](../README.md) · [Fuente](../../../crates/host/src/agy.rs#L833) · `Turn::compact`

Cuando Deck activa la compactación automática, envía un comando a la sesión actual a través de `session/prompt`. Es una petición puntual al runner. El código de Deck no incluye aquí las instrucciones internas con las que Antigravity resume el contexto.

## Significado en español

Compactá el contexto de esta sesión. El comando literal se conserva en inglés.

<details>
<summary>Comparar con el original</summary>

```text
/compact
```

</details>
