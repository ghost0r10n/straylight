# La guía

Desde cero hasta tu primera aplicación abierta, y después todo lo demás. Necesitas Linux y una terminal. El programa habla inglés: aquí verás qué significan sus mensajes.

> **Versión de prueba.** Ningún experto externo ha revisado todavía su seguridad. No le confíes nada delicado.

## {install} Instalar

Descarga el archivo para tu ordenador desde la [página de versiones](https://github.com/ghost0r10n/straylight/releases): `x86_64` para casi todos los PC, `aarch64` para los ARM. Luego, en la carpeta donde lo guardaste:

```
tar -xf stray-*-linux-*.tar.gz
sudo install stray-*-linux-*/stray /usr/local/bin/stray
stray --version
```

Hazlo en los dos dispositivos. No necesita nada más, en cualquier Linux común desde 2018 más o menos. La versión ARM todavía no se ha probado.

Sin permisos de administrador, sáltate la segunda línea y desde la carpeta extraída escribe `./stray` cada vez que leas `stray`.

Para comprobar la descarga, en la misma página está `SHA256SUMS`. Para compilarlo tú, con Rust 1.92 o más reciente:

```
git clone https://github.com/ghost0r10n/straylight
cd straylight
cargo build --release
```

El programa queda en `target/release/stray`.

Para actualizar, haz lo mismo con el archivo nuevo, y luego para y vuelve a iniciar Straylight. Tus redes se conservan.

## {connect} Conectar dos dispositivos

Los nombres son ejemplos: elige los tuyos, con letras minúsculas, cifras y guiones.

**1. En el ordenador de casa**, crea la red y déjala encendida:

```
stray create home --name home-pc
stray start
```

Puedes elegir una contraseña: hará falta para invitar y quitar dispositivos. Después verás la **clave de recuperación**, una sola vez. Escríbela en papel.

**2. En otra terminal del ordenador de casa**, crea una invitación:

```
stray invite
```

**3. En el portátil**, escribe el código cuando te lo pida:

```
stray join --name laptop
```

**4. En las dos pantallas aparece el mismo número.** Compáralos y luego responde `y` (sí) en las dos. Si son distintos, responde `n`: otra persona tiene el código.

**5. También en el portátil**, enciende la red:

```
stray start
```

El código sirve una sola vez, durante diez minutos. Es un secreto: dáselo solo a quien quieras dejar entrar.

## {services} Abrir un servicio

Sirve cualquier cosa que responda en un puerto TCP. Si todavía no tienes nada, entra en una carpeta del ordenador de casa y deja esto encendido:

```
python3 -m http.server 8080 --bind 127.0.0.1
```

En el ordenador de casa, ábrelo a todos tus dispositivos, o solo a algunos:

```
stray expose 8080
stray expose 8080 --to laptop
```

En el portátil, conéctate y ponle un nombre:

```
stray connect home-pc:8080 --as photos
```

Ahora abre en el navegador la dirección que te muestra, normalmente `http://photos.home.localhost:7777`. Los programas que no son navegadores usan `127.0.0.1:8080`. Si ese puerto estaba ocupado, el comando te dice cuál ha elegido.

Para elegir tú el puerto:

```
stray connect home-pc:8080 --port 9000
```

Para cerrar, en el portátil y en el ordenador de casa:

```
stray connect home-pc:8080 --close
stray expose 8080 --close
```

> Una página web de otro dispositivo puede revelar tu dirección de Internet a quien la gestiona. Ábrela solo si confías en ese dispositivo.

## {devices} Ver y quitar dispositivos

```
stray list
```

Muestra quién está conectado, qué está abierto y las direcciones exactas. Otros programas pueden leer `stray list --json`.

Para quitar un dispositivo, desde el ordenador del propietario:

```
stray remove laptop
```

Sus conexiones se cierran enseguida y los demás pasan a direcciones nuevas. Lo que ya copió se lo queda.

> Un dispositivo que estaba apagado no puede saberlo. Después de quitar a alguien, enciende tus dispositivos de uno en uno, con el del propietario encendido.

## {networks} Más de una red

Cada red tiene sus claves, sus direcciones y sus dispositivos. Crea otra, o entra en ella, de la misma manera. Luego puedes verlas todas:

```
stray networks
```

Si tienes más de una, di a cuál te refieres:

```
stray start -n office
stray invite -n office
```

Si dos tienen el mismo nombre, la segunda pasa a ser `home-2`, solo en este ordenador.

Para quitar una red de este ordenador, con sus claves:

```
stray delete office
```

Te pide que escribas su nombre, y no se puede deshacer. Si la red es de otra persona, pídele también que quite tu dispositivo.

## {autostart} Iniciar con el ordenador

`stray start` dura mientras su terminal esté abierta. Para que la red vuelva sola, páralo con Ctrl-C y escribe, en Linux con systemd:

```
stray autostart
```

Si tu sistema pide un administrador, te dice qué escribir. Repítelo después de actualizar o mover el programa. Para volver atrás:

```
stray autostart --off
```

## {names} Tus propios nombres, con https

En Linux con systemd-resolved, las direcciones pueden perder el número de puerto y ganar el candado:

```
stray domain
```

Crea un certificado, lo añade a Chromium y Firefox, y muestra una línea para ejecutar una sola vez como administrador. Después, la página está en `https://photos.home.internal`.

- El certificado y su clave nunca salen de este ordenador, y solo valen para estos nombres.
- Si tu navegador tiene su propio “DNS seguro”, apágalo o excluye tu dominio.
- Una sola red por ordenador.
- Necesita `certutil`: el paquete se llama `libnss3-tools`, `nss-tools` o `nss.tools`.

Para volver atrás:

```
stray domain --remove
```

## {speed} Velocidad

Por Tor, cuenta con medio megabyte por segundo y un segundo de espera aproximadamente. Va bien para documentos, fotos, sitios web y terminales. No para vídeo ni copias de seguridad grandes.

### Archivos grandes, casi el doble de rápido
Para los archivos grandes, Straylight puede usar hasta cuatro caminos de Tor a la vez. Inícialo así en **los dos** dispositivos, o no cambiará nada:

```
stray start --paths 4
```

Si se inicia con el ordenador:

```
stray autostart --paths 4
```

> Es decisión tuya. Más caminos gastan más del ancho de banda que prestan los voluntarios, y algunos repetidores podrían frenarte o rechazarte. Con un solo camino, como siempre, usas Tor como cualquier otra persona, y eres algo más discreto.

### Sin Tor, solo si lo pides

Dos dispositivos que confían el uno en el otro también pueden hablarse **directamente, sin Tor**. Pídelo en los dos, nombrando al otro. En el ordenador de casa:

```
stray start --direct laptop
```

En el portátil:

```
stray start --direct home-pc
```

Si las redes lo permiten, `stray list` dice `DIRECT`. Si no, todo sigue por Tor.

**A qué renuncias, solo con ese dispositivo:** cada uno conoce la dirección de Internet del otro, para siempre, y quien gestiona tu conexión puede ver que os habláis. Para volver atrás, inicia sin `--direct`: vuelve a ser solo Tor.

Si se inicia con el ordenador, lo pides una vez y vale siempre:

```
stray autostart --direct laptop
```

Vale también para un dispositivo nuevo que entre con ese nombre. Para volver atrás, escribe otra vez `stray autostart` sin `--direct`.

## {recovery} Contraseña y clave de recuperación

Para poner, cambiar o quitar la contraseña, para el programa y escribe:

```
stray password
```

**¿Has perdido la contraseña, o el ordenador del propietario?** En un dispositivo que siga en la red, con el programa parado:

```
stray recover
```

Te pide la clave de recuperación y convierte ese dispositivo en el nuevo propietario. Después inícialo y quita el que has perdido.

Quien tiene la clave de recuperación puede quedarse con la red. No se la des a nadie.

## {limits} Qué no protege

- **No te hace invisible.** Quien gestiona tu conexión puede ver que usas Tor.
- **No es para quien correría peligro si lo descubrieran.** Hay estudios sobre cómo localizar, con tiempo y medios, a quien mantiene un servicio en Tor.
- **No arregla un dispositivo infectado**, ni te defiende de alguien a quien has invitado.
- **Los demás programas de tu ordenador** pueden usar los servicios que abriste con `connect`. En lo que importa, mantén una contraseña.
- **En algunos países y en algunas redes Tor está bloqueado o prohibido.** Compruébalo antes. Esta versión no sabe saltarse los bloqueos.

La lista completa, para quien quiera los detalles, está en el [modelo de amenazas](https://github.com/ghost0r10n/straylight/blob/main/THREAT-MODEL.md), en inglés.

## {trouble} Cuando algo no funciona

### “Straylight is not running”
Straylight está apagado. Inicia `stray start` en otra terminal y déjala abierta, o usa `stray autostart`.

### “Straylight is already running with this folder”
Ya está encendido, quizá se inició solo. Páralo con Ctrl-C en su terminal. Si se inicia solo, el mensaje te dice cómo pararlo.

### “which network? Add --network NAME”
Este ordenador tiene más de una red. Añade `-n` y el nombre, por ejemplo `stray list -n home`.

### El portátil sigue buscando el otro dispositivo
Normalmente tarda segundos, a veces unos minutos. Comprueba que en casa `stray start` y `stray invite` sigan encendidos. A los diez minutos el código caduca: crea otro.

### Los números son distintos
Responde `n` en los dos y crea otra invitación. No ha entrado nadie.

### La página no se abre
1. Justo después de una invitación, espera un minuto.
2. Escribe `stray list` en los dos: ¿está conectado el otro dispositivo? ¿Está el puerto abierto para este?
3. En el ordenador de casa, ¿se abre la página en `http://127.0.0.1:8080`? Si no, el problema está en la aplicación, no en Straylight.

### “Tor cannot be reached”
No se puede llegar a Tor. Comprueba la conexión a Internet y el reloj del ordenador: Tor necesita la hora correcta. Algunas redes bloquean Tor. Straylight espera y vuelve a intentarlo, y nunca toma otro camino.

### Otra cosa
Escríbenos en [GitHub](https://github.com/ghost0r10n/straylight/issues). No pegues nunca códigos de invitación ni claves de recuperación. Si es un fallo de seguridad, lee antes [SECURITY.md](https://github.com/ghost0r10n/straylight/blob/main/SECURITY.md).

## {commands} Todos los comandos

| Comando | Qué hace |
|---|---|
| `stray create NETWORK --name DEVICE` | Crea una red. Este dispositivo es su propietario |
| `stray start` | Mantiene encendido este dispositivo. Ctrl-C lo para |
| `stray start --paths 4` | Usa hasta cuatro caminos de Tor para archivos grandes, si el otro dispositivo también lo hace. Vale también para `autostart` |
| `stray start --direct NAMES` | Permite la conexión directa con estos dispositivos. Vale también para `autostart` |
| `stray autostart` | Se inicia con el ordenador. `--off` para dejarlo |
| `stray invite` | Crea un código de invitación |
| `stray join --name DEVICE` | Entra en una red con un código |
| `stray list` | Muestra dispositivos y servicios. `--json` para otros programas |
| `stray remove DEVICE` | Quita un dispositivo |
| `stray expose PORT` | Abre un servicio a tus dispositivos. `--to NAMES` solo para algunos, `--close` para dejarlo |
| `stray connect DEVICE:PORT` | Llega a un servicio. `--as NAME`, `--port PORT`, `--close` |
| `stray domain` | Nombres con https. `--remove` para volver atrás |
| `stray networks` | Muestra las redes de este ordenador. `--json` para otros programas |
| `stray delete NETWORK` | Borra una red de este ordenador |
| `stray password` | Pone, cambia o quita la contraseña |
| `stray recover` | Convierte este dispositivo en el propietario, con la clave de recuperación |

`NETWORK` es la red, `DEVICE` el dispositivo, `NAMES` uno o más nombres separados por comas. `-n NAME` elige la red, en todos los comandos menos `create` y `join`. `--folder FOLDER` usa una red guardada en otro sitio. `stray COMMAND --help` cuenta más, en inglés.

**¿Estás creando una aplicación?** La biblioteca, el diseño y las mediciones están en [GitHub](https://github.com/ghost0r10n/straylight#for-developers), en inglés.
