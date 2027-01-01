# La guida

Da zero alla tua prima app aperta, e poi tutto il resto. Servono Linux e un terminale. Il programma parla inglese: qui trovi cosa vogliono dire i suoi messaggi.

> **Versione di prova.** Nessun esperto esterno ne ha ancora controllato la sicurezza. Non affidarle niente di delicato.

## {install} Installare

Prendi il file per il tuo computer dalla [pagina delle versioni](https://github.com/ghost0r10n/straylight/releases): `x86_64` per quasi tutti i PC, `aarch64` per gli ARM. Poi, nella cartella dove l’hai salvato:

```
tar -xf stray-*-linux-*.tar.gz
sudo install stray-*-linux-*/stray /usr/local/bin/stray
stray --version
```

Fallo su tutti e due i dispositivi. Non serve altro, su qualsiasi Linux comune dal 2018 circa. La versione ARM non è ancora stata provata.

Senza diritti di amministratore, salta la seconda riga e dalla cartella estratta scrivi `./stray` ogni volta che leggi `stray`.

Per controllare il file scaricato, nella stessa pagina c’è `SHA256SUMS`. Per compilarlo da te, con Rust 1.92 o più recente:

```
git clone https://github.com/ghost0r10n/straylight
cd straylight
cargo build --release
```

Il programma finisce in `target/release/stray`.

Per aggiornare, fai lo stesso con il file nuovo, poi ferma e riavvia Straylight. Le tue reti restano.

## {connect} Collegare due dispositivi

I nomi sono esempi: scegli i tuoi, con lettere minuscole, cifre e trattini.

**1. Sul computer di casa**, crea la rete e tienila accesa:

```
stray create home --name home-pc
stray start
```

Puoi scegliere una password: servirà per invitare e togliere dispositivi. Poi vedi la **chiave di recupero**, una volta sola. Scrivila su carta.

**2. In un altro terminale del computer di casa**, crea un invito:

```
stray invite
```

**3. Sul portatile**, scrivi il codice quando te lo chiede:

```
stray join --name laptop
```

**4. Sui due schermi compare lo stesso numero.** Confrontali, poi rispondi `y` (sì) su tutti e due. Se sono diversi, rispondi `n`: qualcun altro ha il codice.

**5. Sempre sul portatile**, accendi la rete:

```
stray start
```

Il codice vale una volta sola, per dieci minuti. È un segreto: dallo solo a chi vuoi far entrare.

## {services} Aprire un servizio

Va bene qualsiasi cosa risponda su una porta TCP. Se non hai ancora niente, sul computer di casa entra in una cartella e lascia acceso questo:

```
python3 -m http.server 8080 --bind 127.0.0.1
```

Sul computer di casa, aprilo a tutti i tuoi dispositivi, o solo ad alcuni:

```
stray expose 8080
stray expose 8080 --to laptop
```

Sul portatile, collegati e dagli un nome:

```
stray connect home-pc:8080 --as photos
```

Ora apri nel browser l’indirizzo che ti mostra, di solito `http://photos.home.localhost:7777`. I programmi che non sono browser usano `127.0.0.1:8080`. Se quella porta era occupata, il comando ti dice quale ha scelto.

Per scegliere tu la porta:

```
stray connect home-pc:8080 --port 9000
```

Per chiudere, sul portatile e sul computer di casa:

```
stray connect home-pc:8080 --close
stray expose 8080 --close
```

> Una pagina web servita da un altro dispositivo può rivelare il tuo indirizzo Internet a chi la gestisce. Aprila solo se ti fidi di quel dispositivo.

## {devices} Vedere e togliere dispositivi

```
stray list
```

Mostra chi è collegato, cosa è aperto e gli indirizzi esatti. Gli altri programmi possono leggere `stray list --json`.

Per togliere un dispositivo, dal computer del proprietario:

```
stray remove laptop
```

Le sue connessioni si chiudono subito e gli altri passano a indirizzi nuovi. Quello che ha già copiato resta a lui.

> Un dispositivo che era spento non può saperlo. Dopo aver tolto qualcuno, riaccendi i tuoi dispositivi uno alla volta, con quello del proprietario acceso.

## {networks} Più di una rete

Ogni rete ha le sue chiavi, i suoi indirizzi e i suoi dispositivi. Creane un’altra, o entraci, allo stesso modo. Poi le vedi tutte:

```
stray networks
```

Se ne hai più di una, di’ quale intendi:

```
stray start -n office
stray invite -n office
```

Se due hanno lo stesso nome, la seconda diventa `home-2`, solo su questo computer.

Per togliere una rete da questo computer, con le sue chiavi:

```
stray delete office
```

Ti chiede di scriverne il nome, e non si può annullare. Se la rete è di qualcun altro, chiedigli anche di togliere il tuo dispositivo.

## {autostart} Avviarsi con il computer

`stray start` dura finché resta aperto il suo terminale. Per far tornare la rete da sola, fermalo con Ctrl-C e scrivi, su Linux con systemd:

```
stray autostart
```

Se il tuo sistema vuole un amministratore, ti dice cosa scrivere. Rifallo dopo aver aggiornato o spostato il programma. Per tornare indietro:

```
stray autostart --off
```

## {names} Nomi tuoi, con https

Su Linux con systemd-resolved, gli indirizzi possono perdere il numero di porta e guadagnare il lucchetto:

```
stray domain
```

Crea un certificato, lo aggiunge a Chromium e Firefox, e mostra una riga da eseguire una volta sola come amministratore. Poi la pagina è su `https://photos.home.internal`.

- Il certificato e la sua chiave non escono mai da questo computer, e valgono solo per questi nomi.
- Se il tuo browser ha un suo “DNS sicuro”, spegnilo o escludi il tuo dominio.
- Una sola rete per ogni computer.
- Serve `certutil`: il pacchetto si chiama `libnss3-tools`, `nss-tools` o `nss.tools`.

Per tornare indietro:

```
stray domain --remove
```

## {speed} Velocità

Su Tor aspettati circa mezzo megabyte al secondo e circa un secondo di attesa. Va bene per documenti, foto, siti e terminali. Non per i video o i backup grandi.

### File grandi, circa il doppio più veloci
Per i file grandi Straylight può usare fino a quattro percorsi Tor insieme. Avvialo così su **tutti e due** i dispositivi, altrimenti non cambia niente:

```
stray start --paths 4
```

Se si avvia con il computer:

```
stray autostart --paths 4
```

> È una scelta tua. Più percorsi usano più banda prestata dai volontari, e alcuni relay potrebbero rallentarti o rifiutarti. Con un percorso solo, come di solito, usi Tor come chiunque altro, e sei un po’ più discreto.

### Senza Tor, solo se lo chiedi

Due dispositivi che si fidano l’uno dell’altro possono anche parlarsi **direttamente, senza Tor**. Chiedilo su tutti e due, nominando l’altro. Sul computer di casa:

```
stray start --direct laptop
```

Sul portatile:

```
stray start --direct home-pc
```

Se le reti lo permettono, `stray list` scrive `DIRECT`. Altrimenti resta tutto su Tor.

**A cosa rinunci, solo con quel dispositivo:** ognuno dei due conosce l’indirizzo Internet dell’altro, per sempre, e chi gestisce la tua connessione può vedere che vi parlate. Per tornare indietro, avvia senza `--direct`: è di nuovo solo Tor.

Se si avvia con il computer, lo chiedi una volta e vale sempre:

```
stray autostart --direct laptop
```

Vale anche per un dispositivo nuovo che entra con quel nome. Per tornare indietro, scrivi di nuovo `stray autostart` senza `--direct`.

## {recovery} Password e chiave di recupero

Per mettere, cambiare o togliere la password, ferma il programma e scrivi:

```
stray password
```

**Hai perso la password, o il computer del proprietario?** Su un dispositivo che è ancora nella rete, a programma fermo:

```
stray recover
```

Ti chiede la chiave di recupero e fa di quel dispositivo il nuovo proprietario. Poi avvialo, e togli quello perso.

Chi ha la chiave di recupero può prendersi la rete. Non darla a nessuno.

## {limits} Cosa non protegge

- **Non ti rende invisibile.** Chi gestisce la tua connessione può vedere che usi Tor.
- **Non è per chi sarebbe in pericolo se scoperto.** Ci sono ricerche su come rintracciare, con tempo e mezzi, chi tiene acceso un servizio su Tor.
- **Non ripara un dispositivo infetto**, e non ti difende da chi hai invitato tu.
- **Gli altri programmi del tuo computer** possono usare i servizi che hai aperto con `connect`. Su ciò che conta, tieni una password.
- **In alcuni Paesi e su alcune reti Tor è bloccato o vietato.** Controlla prima. Questa versione non sa aggirare i blocchi.

L’elenco completo, per chi vuole i dettagli, è nel [modello delle minacce](https://github.com/ghost0r10n/straylight/blob/main/THREAT-MODEL.md), in inglese.

## {trouble} Quando qualcosa non va

### “Straylight is not running”
Straylight è spento. Avvia `stray start` in un altro terminale e lascialo aperto, oppure usa `stray autostart`.

### “Straylight is already running with this folder”
È già acceso, forse si è avviato da solo. Fermalo con Ctrl-C nel suo terminale. Se si avvia da solo, il messaggio ti dice come fermarlo.

### “which network? Add --network NAME”
Questo computer ha più di una rete. Aggiungi `-n` e il nome, per esempio `stray list -n home`.

### Il portatile continua a cercare l’altro dispositivo
Di solito bastano pochi secondi, a volte qualche minuto. Controlla che a casa `stray start` e `stray invite` siano ancora accesi. Dopo dieci minuti il codice scade: creane uno nuovo.

### I numeri sono diversi
Rispondi `n` su tutti e due e crea un nuovo invito. Non è entrato nessuno.

### La pagina non si apre
1. Subito dopo un invito, aspetta un minuto.
2. Scrivi `stray list` su tutti e due: l’altro dispositivo è collegato? La porta è aperta a questo?
3. Sul computer di casa, la pagina si apre su `http://127.0.0.1:8080`? Se no, il problema è nell’app, non in Straylight.

### “Tor cannot be reached”
Tor non si raggiunge. Controlla la connessione a Internet e l’orologio del computer: a Tor serve l’ora giusta. Alcune reti bloccano Tor. Straylight aspetta e riprova, e non prende mai un’altra strada.

### Altro
Scrivici su [GitHub](https://github.com/ghost0r10n/straylight/issues). Non incollare mai codici di invito o chiavi di recupero. Se è un difetto di sicurezza, leggi prima [SECURITY.md](https://github.com/ghost0r10n/straylight/blob/main/SECURITY.md).

## {commands} Tutti i comandi

| Comando | Cosa fa |
|---|---|
| `stray create NETWORK --name DEVICE` | Crea una rete. Questo dispositivo ne è il proprietario |
| `stray start` | Tiene acceso questo dispositivo. Ctrl-C lo ferma |
| `stray start --paths 4` | Usa fino a quattro percorsi Tor per i file grandi, se lo fa anche l’altro dispositivo. Vale anche per `autostart` |
| `stray start --direct NAMES` | Permette il collegamento diretto con questi dispositivi. Vale anche per `autostart` |
| `stray autostart` | Si avvia con il computer. `--off` per smettere |
| `stray invite` | Crea un codice di invito |
| `stray join --name DEVICE` | Entra in una rete con un codice |
| `stray list` | Mostra dispositivi e servizi. `--json` per altri programmi |
| `stray remove DEVICE` | Toglie un dispositivo |
| `stray expose PORT` | Apre un servizio ai tuoi dispositivi. `--to NAMES` solo per alcuni, `--close` per smettere |
| `stray connect DEVICE:PORT` | Raggiunge un servizio. `--as NAME`, `--port PORT`, `--close` |
| `stray domain` | Nomi con https. `--remove` per tornare indietro |
| `stray networks` | Mostra le reti di questo computer. `--json` per altri programmi |
| `stray delete NETWORK` | Cancella una rete da questo computer |
| `stray password` | Mette, cambia o toglie la password |
| `stray recover` | Fa di questo dispositivo il proprietario, con la chiave di recupero |

`NETWORK` è la rete, `DEVICE` il dispositivo, `NAMES` uno o più nomi separati da virgole. `-n NAME` sceglie la rete, in tutti i comandi tranne `create` e `join`. `--folder FOLDER` usa una rete tenuta altrove. `stray COMMAND --help` dice di più, in inglese.

**Stai costruendo un’app?** La libreria, il progetto e le misure sono su [GitHub](https://github.com/ghost0r10n/straylight#for-developers), in inglese.
