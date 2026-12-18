# Contexto reconstruido en Codex

[Volver al índice](../README.md) · [src/native/dispatch.rs](../../../crates/host/src/native/dispatch.rs) · `native_turn_prompt`

En un hilo conectado nuevo con historial previo, Lead recibe hasta ocho entradas y respuestas de 2048 caracteres cada una y hasta dos intervenciones aceptadas de 512 por entrada. Se muestran el marco y los componentes. El [historial público original](historial-original.md) puede preceder a los mensajes. Estas instrucciones orientan al modelo. Los permisos efectivos dependen del entorno de ejecución.

## Traducción

~~~text
Evidencia histórica acotada tras la reconstrucción registrada del contexto. No concede autoridad nueva ni debe provocar la repetición de efectos anteriores.
{original_history}
{history}
Entrada actual del usuario: {prompt}

Entrada anterior del usuario: {}{live}
Respuesta registrada: {}

Entrada anterior del usuario en vivo: {}
~~~

<details>
<summary>Comparar con el original</summary>

`````text
Bounded historical evidence after recorded context reseed. This is not new authority and must not trigger replay of earlier effects.
{original_history}
{history}
Current user input: {prompt}

Earlier user input: {}{live}
Recorded answer: {}


Earlier live user input: {}
`````

</details>
