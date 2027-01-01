# ¿Qué es JeikCode?

Este agente te pertenece.

JeikCode es un agente de programación con IA minimalista, obsesionado con la caché y de alta libertad, construido en Rust. Cada prompt está diseñado para un contexto ligero, almacenamiento en caché agresivo e intención clara. Cada herramienta ha sido perfeccionada repetidamente por el autor. Cada interacción y decisión de diseño proviene de observar prácticamente todos los agentes del mercado.

Funciona con modelos orientados a herramientas desde los más ligeros hasta los de frontera, incluyendo Claude, Grok, DeepSeek y Step, así como modelos orientados a terminal como GPT y Mimo.

## Multiplataforma y memoria mínima

JeikCode es compatible con Windows, Linux, macOS, OpenWrt, iStoreOS y casi cualquier plataforma común. Sin servidores MCP montados, el arranque en frío del backend consume tan solo 20 MB de memoria. Se ejecuta en escritorio, TUI y web, e incluso puede ejecutarse en un router común de 256 MB, cajas Amlogic, Raspberry Pi, dispositivos NAS y servidores de gama baja. El acceso remoto admite HTTP y HTTPS.

<ProductFigure
  src="/images/product/desktop-workspace.png?v=2"
  alt="Espacio de trabajo de escritorio de JeikCode con sesiones, grafo de código y controles de Git"
  title="Espacio de trabajo de escritorio"
  description="Las sesiones, los grafos de código, las operaciones de Git y el editor conviven en un mismo espacio de trabajo."
/>

SSH nativo y un potente modo Bot Team están en la hoja de ruta.

## Minimalista

Un agente de IA no es mejor simplemente por ser más pequeño.

Si has construido agentes en serio, sabes que el verdadero trabajo consiste en reducir la reinvención de la rueda, las trazas de razonamiento inútiles, los errores de herramientas, los errores de formato y los problemas de compatibilidad sintáctica que el código puede resolver. El modelo debe centrarse en el problema en sí, porque esa es la parte costosa.

## Alta eficiencia de caché

Cada solicitud de JeikCode sigue el comportamiento de los cuatro principales protocolos de IA. Las tasas de acierto de caché pueden alcanzar el 99 % o más, preservando la velocidad del primer token y manteniendo los costos bajo control.

<ProductFigure
  src="/images/product/cache-hit-rate.png?v=2"
  alt="Panel de uso de tokens y caché de JeikCode"
  title="Aciertos de caché y uso de tokens"
  description="Inspecciona el uso de contexto, entrada, caché y salida directamente después de cada solicitud."
/>

## Velocidad

Nos inspiramos en CodeGraph, el MCP de grafo de código de código abierto que se volvió enormemente popular. Sin embargo, en producción no nos funcionó bien: favorece los símbolos de código sobre el lenguaje natural.

Por eso el autor creó CodeExplore, una herramienta local de grafo de código vectorizado construida en torno a esa idea. Te permite encontrar el código de negocio principal directamente mediante lenguaje natural, con un diseño de contexto de herramientas extremadamente contenido.

## Control total

Tenemos la libertad de Pi, pero con mayor contención que el minimalismo de Pi.

Puedes personalizar cada prompt, herramienta, servidor MCP, Skill, regla global y alcance de proyecto de JeikCode. Pi es un buen producto de agente, pero su experiencia de razonamiento puede resultar hostil para los agentes: un diseño minimalista de herramientas y la configuración del contexto convierten un comando de un solo paso en cinco pasos de reinvención, mientras que los errores irrelevantes de comillas hacen perder más tiempo.

<ProductFigureGrid
  :items="[
    {
      src: '/images/product/prompt-customization.png?v=2',
      alt: 'Configuración de prompts y reglas de JeikCode',
      title: 'Prompts y reglas',
      description: 'Configura reglas del sistema, estrategia de ejecución y envoltura de prompts de forma global o por espacio de trabajo.',
    },
    {
      src: '/images/product/mcp-configuration.png?v=2',
      alt: 'Gestión de servidores MCP de JeikCode',
      title: 'Servidores MCP',
      description: 'Gestiona herramientas externas, estado de conexión y alcance en un solo lugar.',
    },
    {
      src: '/images/product/context-compact.png?v=2',
      alt: 'Gestión de Skills de JeikCode',
      title: 'Skills',
      description: 'Convierte el conocimiento del dominio en flujos de trabajo reutilizables que se activan bajo demanda.',
    },
  ]"
/>

## Interacción

Cada atajo y detalle de diseño proviene de los propios puntos de dolor del autor.

Puedes responder a las preguntas del agente con las teclas numéricas, retroceder con Esc, enviar con Enter y usar un historial de comandos arriba/abajo similar al de la terminal. El editor también admite edición con vista previa Ctrl+Shift+V al estilo de VS Code.

Una vez que te acostumbres a JeikCode, te quejarás del diseño de atajos de cualquier otro agente.

<ProductFigure
  src="/images/product/tui-session.png?v=2"
  alt="Sesión TUI de terminal de JeikCode"
  title="TUI de terminal"
  description="Los comandos, la ejecución de herramientas y el historial de conversación permanecen en un único flujo centrado en el teclado."
/>

## Modelos y protocolos

JeikCode admite de forma nativa los protocolos OpenAI Chat Completions, OpenAI Responses, Anthropic Messages y Google Gemini, conectándose a modelos como Claude, GPT, DeepSeek, Grok, Step y Mimo a través de esos protocolos.

## Hoja de ruta

- Acceso SSH nativo
- Potente modo Bot Team

## Próximos pasos

- [Instalar JeikCode](./installation)
- [Inicio rápido](./getting-started)
- [Configurar modelos](./configuration)