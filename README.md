# Straylight

**Una rete privata tra i tuoi dispositivi. Ci entra solo chi inviti tu.**

Il computer di casa, il portatile, il PC di tua madre: con Straylight si raggiungono tra loro ovunque siano, come se fossero nella stessa stanza. Non serve un account, non si paga nulla, non devi toccare il router.

> **Versione di prova.** Nessun esperto esterno ha ancora controllato la sicurezza. Non usarla per cose delicate. Hai trovato una falla? Leggi [SECURITY.md](SECURITY.md).

## A cosa serve
- Rivedere da fuori le **foto** che stanno sul PC di casa.
- Usare il **tuo server** senza metterlo su Internet.
- **Aiutare un genitore** con il computer, da lontano.
- Condividere i **documenti di un piccolo studio** tra poche persone.

## Come funziona, in breve
I tuoi dispositivi si parlano attraverso **Tor**, una rete tenuta in piedi da volontari e nata per proteggere la privacy. I messaggi passano da più computer in giro per il mondo e nessuno di questi sa insieme chi sei, con chi parli e cosa dici. In più, Straylight cifra tutto da un tuo dispositivo all'altro.

Non c'è un'azienda in mezzo: la rete esiste finché i tuoi dispositivi sono accesi. Straylight non raccoglie nessun dato.

## Collega due dispositivi
Per ora serve Linux e un po' di confidenza con il terminale.

**1. Sul PC di casa**, crea la rete e lasciala accesa:
```
stray crea casa --nome pc-casa
stray avvia
```
Puoi scegliere una **password**: servirà per invitare e togliere dispositivi. Ti viene poi mostrata una **chiave di recupero**: scrivila su carta. Serve se quel PC si rompe o se dimentichi la password.

**2. Invita il portatile**, da un altro terminale del PC di casa:
```
stray invita
```

**3. Sul portatile**, scrivi il codice che hai ricevuto:
```
stray entra --nome portatile
stray avvia
```
Sui due schermi appare lo stesso numero. Se coincide, conferma sul PC di casa.

**4. Usa un servizio.** Se sul PC di casa hai un sito o un programma sulla porta 8080:
```
stray esponi 8080              # sul PC di casa
stray collega pc-casa:8080     # sul portatile
```
Ora sul portatile lo trovi all'indirizzo `http://127.0.0.1:8080`. Subito dopo un invito può volerci un minuto.

Per aprirlo solo a qualcuno: `stray esponi 8080 --a portatile`.

Per vedere chi c'è: `stray lista`. Per togliere un dispositivo: `stray togli portatile`. Per cambiare la password, a programma fermo: `stray password`.

## Cosa protegge
- Quello che i dispositivi si dicono: nessuno in mezzo può leggerlo.
- L'ingresso: chi non hai invitato resta fuori, anche se scopre l'indirizzo.
- Chi togli resta fuori: gli altri dispositivi cambiano da soli il proprio indirizzo nella rete, e quello che conosceva smette di funzionare.
- Il tuo indirizzo Internet: Straylight non lo comunica agli altri dispositivi. Se Tor non funziona si ferma, e non prova altre strade.

## Cosa non protegge
- **Non ti rende invisibile.** Chi gestisce la tua connessione può vedere che usi Tor.
- **Non è adatta a chi rischia grosso se viene scoperto.** Esistono studi su come risalire, con tempo e mezzi, a chi tiene acceso un servizio su Tor. Usiamo la difesa più forte che Tor offre, ma nessuno può garantire che basti.
- **Non ripara un dispositivo infetto**, e non ti difende da una persona che hai invitato tu.
- **Le pagine web degli altri dispositivi** possono far scoprire il tuo indirizzo Internet a chi le gestisce. Aprile solo se ti fidi.
- Gli altri programmi sul tuo PC possono usare i servizi che hai aperto con `collega`.
- Un dispositivo spento non sa subito che ne hai tolto un altro: lo impara quando torna in rete, e possono volerci alcuni minuti.
- Ciò che un dispositivo ha già copiato resta suo anche dopo averlo tolto.

**In alcuni paesi e in alcune reti Tor è bloccato o vietato.** Informati prima di usarlo. Questa versione non sa aggirare i blocchi.

## Quanto è veloce
Va bene per documenti, foto, siti e terminale. Non è adatto a video e grandi copie di sicurezza: aspettati circa un terzo di MB al secondo e un secondo di ritardo. Ogni tanto uno scaricamento si blocca e va ripetuto. Le misure sono in [MISURE.md](MISURE.md).

La banda di Tor è donata da volontari: non sprecarla. Puoi [aiutare anche tu](https://community.torproject.org/relay/) o [fare una donazione](https://donate.torproject.org/).

## Vederlo in funzione
Una pagina locale con due dispositivi finti sullo stesso PC, collegati davvero attraverso Tor:
```
cargo run --release -p demo      # poi apri http://127.0.0.1:7777
```
Per aprirla da un altro dispositivo aggiungi porta e indirizzo di questo PC nella tua VPN: `cargo run --release -p demo -- 7777 INDIRIZZO`. Chi raggiunge quell'indirizzo può premere i pulsanti.

## Per chi sviluppa
La libreria è in `crates/straylight`, il comando in `crates/stray`. Scelte e limiti sono in [PROGETTO.md](PROGETTO.md).
```
nix-shell                      # oppure Rust 1.92+, pasta, tcpdump
cargo test                     # veloce, senza Tor
cargo clippy --workspace --all-targets
cargo build --release
STRAY=target/release/stray prove/prova-tor.sh /tmp/prova    # vera, con Tor
```

Straylight non è un prodotto del Tor Project e non è approvato da loro.

Licenza: MIT oppure Apache-2.0, a scelta.

*Il nome viene dalla villa chiusa di «Neuromante», di William Gibson.*
