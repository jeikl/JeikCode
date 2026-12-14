# Endpoints de compatibilidad de API (OpenAI, Anthropic)

Cuando se inicia con `jeikcode --host` o `jeikcode serve`, JeikCode expone endpoints HTTP estándar compatibles con LLM en el mismo puerto que la WebUI. Los clientes de terceros, complementos de IDE, herramientas de traducción y agentes de automatización pueden conectarse con sus SDKs existentes.

Estos endpoints **no son un proxy sin estado**. JeikCode es un backend de agente con estado: el prompt, el historial, las herramientas, la lista de verificación, la compactación y el esquema residen en el servidor. Una solicitud se trata como un usuario escribiendo en el compositor de la WebUI y pulsando Enviar. Solo se admite el mensaje de usuario más reciente; el backend gestiona todo lo que sigue.

---

## 1. Endpoints compatibles

| Método | Ruta | Protocolo y descripción |
| :--- | :--- | :--- |
| `POST` | `/v1/chat/completions` | Protocolo compatible con **OpenAI Chat Completions** (streaming SSE, bloques de pensamiento, llamadas a herramientas) |
| `POST` | `/v1/responses` | Protocolo compatible con **OpenAI Responses** |
| `POST` | `/v1/messages` | Protocolo **Anthropic Claude Messages** |
| `GET` | `/v1/models` | Listar todos los modelos montados (IDs con formato `account/model`) |
| `GET` | `/v1/anthropic/models` | Lista de modelos con formato Anthropic (mismos IDs `account/model`) |
| `GET` | `/v1/models/{id}` | Obtener un modelo (compatible con barra inclinada) |
| `GET` | `/v1/sessions` | Listar sesiones de JeikCode; filtrar por `?user=<session-key>` |
| `GET` | `/v1/sessions/{id}` | Leer una sesión por UUID, prefijo o clave exacta `user` |

Los tres endpoints de chat aceptan sus formatos de transmisión nativos y devuelven sus estructuras nativas de respuesta/SSE. Los metadatos específicos de JeikCode son aditivos y residen bajo el objeto `jeikcode`, por lo que los analizadores estándar de SDK pueden ignorarlos.

---

## 2. Autenticación

Envía el token bearer configurado al iniciar:

```http
Authorization: Bearer <your-token>
```

Omite la cabecera únicamente cuando el daemon se haya iniciado con `--no-token`.

---

## 3. Semántica de conversación

### 3.1 Solo se admite el mensaje de usuario más reciente

El backend es propietario del historial de la conversación. Para cada solicitud:

- Solo se utiliza el **último mensaje `role=user`** como el nuevo turno.
- Los mensajes anteriores `user` / `assistant` / `tool`, incluido un prefijo final de asistente, se ignoran.
- Envía el nuevo mensaje de usuario como último mensaje siempre que sea posible; una fila final de assistant/tool se ignora en lugar de reproducirse.
- Los mensajes `system` / `developer` del cliente y las `instructions` de OpenAI Responses se ignoran. El prompt del sistema del backend, las reglas del proyecto (`AGENTS.md`), la memoria, las skills, las herramientas MCP y el glosario son las únicas fuentes de instrucciones.
- Envía el nuevo mensaje de usuario como último mensaje de la solicitud. No reenvíes toda la conversación.

Esto es intencional: es el mismo contrato que un frontend ligero enviando un mensaje a la WebUI. También significa que un historial del lado del cliente no puede compensar la ausencia de una sesión en el servidor: si omites `user`, cada solicitud es una nueva sesión.

### 3.2 `user` es la clave de sesión

`user` es una clave de sesión persistente, no solo un identificador para rastreo de abusos:

```json
{
  "model": "account/model",
  "user": "alice_chat_1",
  "messages": [{ "role": "user", "content": "Analiza este repositorio" }]
}
```

- Mismo valor de `user`: reanuda la misma sesión de JeikCode.
- Valor diferente de `user`: crea una sesión diferente.
- `user` omitido o en blanco: se genera una clave efímera `api-<uuid>` para esa solicitud. Las solicitudes anónimas nunca comparten una sesión global.

El servidor almacena la clave como un `protocol_key` inmutable junto a la sesión, de modo que renombrar la sesión en la WebUI no rompe la reanudación por API. La respuesta siempre incluye la identidad resuelta:

```json
{
  "jeikcode": {
    "session_id": "6fe6640f-d69d-49cc-b581-d3e559d03753",
    "user": "alice_chat_1"
  }
}
```

Los clientes que no puedan establecer `user` pueden leer `jeikcode.session_id` para diagnósticos, pero el contrato de reanudación admitido es la clave `user`. No se requiere ninguna cabecera personalizada ni campo adicional.

### 3.3 Modo Auto, sin modales de aprobación

Cada turno de `/v1/*` se fuerza a aprobación **Auto**:

- Sin `permission_request` y sin modal de aprobación interactivo.
- Sin modal `user_input_request`.
- El selector global de modo de la WebUI (Plan / Build / Accept Edits) no afecta a los turnos de la API.
- Cuando el modelo llama a `request_user_input`, la pregunta se devuelve como texto final del asistente y la llamada a la herramienta se rechaza para que el modelo espere el siguiente mensaje del usuario. El cliente de API responde enviando el siguiente mensaje de usuario.

Este es el modo «el modelo pregunta en texto plano». Una solicitud nunca se bloquea esperando una interacción del navegador.

### 3.4 Una segunda solicitud mientras hay un turno en ejecución lo interrumpe

Estos endpoints utilizan semántica de prioridad al último:

- Una segunda solicitud con el mismo `user` mientras se ejecuta el primer turno detiene el primer turno.
- El servidor espera a que se complete el volcado de instantánea/visualización del primer turno y luego inicia el nuevo turno.
- Esto equivale a la ruta **Detener + Enviar** de la WebUI (la rama `promote` de «Enviar ahora» en una tarjeta de dirección ya en cola), no a `/chat/steer`.
- La espera está limitada a 60 segundos. Si el turno anterior no puede liberarse a tiempo, la solicitud devuelve HTTP 409 `session_busy`.

La redirección real a mitad de turno es una función interactiva con estado y no es representable en una llamada OpenAI/Anthropic de una solicitud y una respuesta. Los clientes que quieran dos mensajes en el mismo turno deben usar la WebUI o un futuro canal explícito de redirección.

### 3.5 Modelo y herramientas

- `model` se resuelve en cada solicitud. Se aceptan IDs `account/model` de `/v1/models`, así como nombres simples de modelo en la red y claves de catálogo heredadas. Las respuestas devuelven el ID canónico `account/model`.
- Las herramientas del backend de JeikCode se ejecutan en el servidor; las llamadas a herramientas se transmiten de vuelta en la forma nativa del protocolo.
- Las definiciones de herramientas suministradas por el cliente y el historial `role=tool` no se utilizan. Si tu agente espera bucles de herramientas del lado del cliente, este endpoint no es un proveedor de modelos sin estado: usa la WebUI o una integración de agente dedicada.
- Las imágenes del mensaje de usuario más reciente se reenvían al modelo seleccionado (o al preprocesador de visión configurado cuando el modelo es solo de texto).

### 3.6 Streaming y sin streaming

- `stream: true` devuelve fragmentos SSE nativos (`/v1/chat/completions`, `/v1/responses`) o eventos SSE de Anthropic.
- `stream: false` devuelve una única respuesta JSON. El recopilador sin streaming entrega la respuesta final orientada al usuario, con el respaldo de guarda Todo: si el turno termina con una herramienta todo tras una respuesta sustancial, se selecciona la respuesta previa a la herramienta en lugar de una breve nota de cierre.
- Cerrar la conexión HTTP cancela el turno propietario, de modo que un timeout del cliente no sigue consumiendo tokens.

---

## 4. Ejemplos

### 4.1 OpenAI Chat Completions

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "Analiza la arquitectura de esta base de código"}
    ],
    "stream": true
  }'
```

Continúa la misma conversación enviando el siguiente mensaje con el mismo `user` y únicamente el nuevo mensaje de usuario:

```bash
curl -X POST http://127.0.0.1:13457/v1/chat/completions \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_chat_1",
    "messages": [
      {"role": "user", "content": "Ahora céntrate en la ruta de admisión de sesiones del daemon"}
    ],
    "stream": true
  }'
```

### 4.2 OpenAI Responses

```bash
curl -X POST http://127.0.0.1:13457/v1/responses \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_responses_1",
    "input": "Resume los modos de fallo probables de este cambio",
    "stream": true
  }'
```

`input` puede ser una cadena o un arreglo de elementos `message` / `input_text`; se acepta `input_image` para el turno de usuario más reciente. `instructions` se acepta a nivel de protocolo pero se ignora, porque el prompt del backend es la autoridad.

### 4.3 Anthropic Messages

```bash
curl -X POST http://127.0.0.1:13457/v1/messages \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer your-token" \
  -d '{
    "model": "deepseek/flash",
    "user": "alice_anthropic_1",
    "max_tokens": 4096,
    "messages": [
      {"role": "user", "content": "Explica el flujo de esquema de sesión"}
    ],
    "stream": true
  }'
```

El campo `system` de Anthropic se acepta pero se ignora por el mismo motivo.

### 4.4 Listar modelos y sesiones

```bash
curl http://127.0.0.1:13457/v1/models \
  -H "Authorization: Bearer your-token"

curl "http://127.0.0.1:13457/v1/sessions?user=alice_chat_1" \
  -H "Authorization: Bearer your-token"
```

---

## 5. Notas de compatibilidad

| Comportamiento | Contrato |
| :--- | :--- |
| Formatos de transmisión | Formatos nativos de OpenAI Chat Completions, OpenAI Responses y Anthropic Messages |
| Historial de conversación | Propiedad del servidor; el historial del cliente se ignora |
| Prompts de sistema del cliente | Ignorados |
| Herramientas y resultados de herramientas del cliente | No utilizados; en su lugar se ejecutan las herramientas del backend de JeikCode |
| Identidad de sesión | Clave `user`; la misma clave reanuda, una clave distinta crea una sesión nueva |
| `user` ausente | Clave efímera `api-<uuid>`; sin sesión global compartida |
| Modo de aprobación | Auto forzado; sin modales de permiso ni de entrada de usuario |
| Segunda solicitud durante ejecución | Interrupción (detener + nuevo turno), no redirección |
| Respuesta final sin streaming | Última respuesta sustancial, con respaldo de guarda Todo |
| Caída de conexión | Cancela el turno propietario |

Si un cliente parece «olvidar» la conversación, verifica que envíe la misma clave `user` en cada solicitud y que no espere que su propio historial `messages` sea reproducido. Cuando se omite `user`, cada solicitud es intencionalmente una sesión nueva.

---

## 6. Solución de problemas

- **La respuesta ignora el prompt de sistema del cliente.** Esperado: el prompt del backend es la única autoridad.
- **El modelo no ve mensajes anteriores del cliente.** Esperado: solo se admite el mensaje de usuario más reciente. Reanuda reutilizando `user`.
- **La WebUI muestra una sesión distinta a la esperada.** Comprueba `jeikcode.session_id` y `user` en la respuesta; la sesión puede haberse creado bajo una clave `api-<uuid>` porque se omitió `user`.
- **Una solicitud devuelve 409 `session_busy`.** El turno anterior no se liberó en 60 segundos. Detenlo desde la WebUI o reintenta cuando se estabilice el turno actual.
- **Un bucle de herramientas del lado del cliente se queda colgado.** El endpoint no acepta resultados de herramientas del cliente. Usa herramientas del lado del servidor o un cliente de agente dedicado.