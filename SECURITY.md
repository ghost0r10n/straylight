# Sicurezza

Straylight è una versione di prova. **Nessun esperto esterno l'ha ancora controllata**: non usarla per cose delicate, né se essere scoperti ti metterebbe in pericolo.

## Hai trovato una falla?
Non aprire una segnalazione pubblica. Usa **Security → Report a vulnerability** in questa pagina GitHub: la legge solo chi mantiene il progetto.

Se il pulsante non c'è, apri una segnalazione pubblica che chieda solo un contatto, senza dettagli.

Non allegare mai chiavi, codici di invito, chiavi di recupero o indirizzi .onion.

## Da dove cominciare a guardare
- Invito e numero di controllo: `crates/straylight/src/invite.rs`
- Elenco firmato e indirizzi: `roster.rs`, `address.rs`
- Canale cifrato: `channel.rs`
- Password del proprietario: `keys.rs`

Scelte e limiti noti sono in [PROGETTO.md](PROGETTO.md).
