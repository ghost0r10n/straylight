# Straylight — pagina di progetto
Stato: approvata, versione 0.2.0 scritta (non legge le reti create con la 0.1.0). Riguarda solo la modalita Solo Tor. Numeri in [MISURE.md](MISURE.md).

## Scelte
| Tema | Proposta | Perche |
|---|---|---|
| Tor | Arti, dentro il programma | Niente programma a parte, adatto ad Android, avvii piu rapidi nella prova. Resta sostituibile: un solo punto del codice lo usa |
| Collegamento | Uno per coppia di dispositivi, con molti canali | Evita di ricostruire il percorso, che e il punto debole di Arti |
| File grossi | Secondo percorso, mai piu di due. **Non ancora fatto** | Il terzo e il quarto non rendono |
| Cifratura tra dispositivi | Noise, libreria `snow`; canali con `yamux` | Note, gia provate. Si aggiunge a quella di Tor |
| Rete | Nomi e porte. Niente IP privati per ora | Nessun permesso di amministratore |
| Modalita | Scelta alla creazione, non si cambia | Nessuno puo declassare una rete Solo Tor |
| Percorso Tor | Difesa piena (`vanguards` in modalita Full) | Opzione prevista da Arti, che di suo usa quella leggera. Rende piu difficile risalire un nodo alla volta fino al nostro IP. Costa circa il 40% di velocita sui file |
| Compressione | No | Rischio di far trapelare informazioni, poco guadagno sui file gia compressi |
| Licenza | MIT oppure Apache-2.0, a scelta | La stessa di Arti e iroh |

## Chiavi
- **Dispositivo:** una chiave per ogni rete, creata sul posto, mai spedita.
- **Indirizzo:** ogni dispositivo sceglie e firma il proprio indirizzo .onion. Gli altri se lo passano insieme all'elenco: non serve che il proprietario sia acceso.
- **Proprietario:** firma l'elenco dei dispositivi. Sta sul dispositivo che crea la rete. Puo essere chiusa da una password (Argon2id e XChaCha20-Poly1305, librerie RustCrypto), chiesta a ogni invito e rimozione: la chiave aperta resta in memoria solo per quell'operazione.
- **Recupero:** mostrata una volta sola, da conservare fuori dal PC. Serve solo a nominare un nuovo proprietario. Chi la ruba controlla la rete.

Stanno in file leggibili solo dall'utente, mai nei registri. Non proteggono da un programma malevolo che gira con lo stesso utente. La password protegge la chiave del proprietario se i file vengono copiati, non se qualcuno spia la tastiera. Messa dopo, la vecchia chiave in chiaro puo restare recuperabile dal disco: meglio sceglierla alla creazione.

## Invito
1. Il proprietario crea un codice: vale una volta, scade in 10 minuti (il primo collegamento puo richiederne 2).
2. Il codice porta a un indirizzo temporaneo, usato solo per gli inviti.
3. I due schermi mostrano lo stesso numero di 6 cifre; il proprietario confronta e conferma. Chi ruba il codice e si mette in mezzo ha una possibilita su un milione che i numeri coincidano.
4. Il nuovo dispositivo entra nell'elenco firmato. L'indirizzo temporaneo sparisce.

## Togliere un dispositivo
- Il proprietario firma un elenco nuovo, con numero crescente. Un elenco piu vecchio viene sempre rifiutato.
- Chi e collegato lo riceve e chiude subito i collegamenti con l'escluso. I dispositivi se lo passano anche tra loro.
- **Limite:** chi era spento non lo sa finche non incontra un dispositivo aggiornato. Al ritorno chiede prima l'elenco agli altri, poi accetta collegamenti. Se trova solo l'escluso, non puo accorgersene: `lista` mostra l'eta dell'elenco.
- Tutti i dispositivi rimasti scelgono un indirizzo nuovo, a caso. Il vecchio si spegne quando tutti conoscono il nuovo, al massimo dopo 30 minuti.
- Chi torna dopo un'assenza lunga conosce solo indirizzi spenti: sono gli altri a chiamarlo, con attese fino a 5 minuti. Se due dispositivi restano senza nessun conoscente aggiornato in comune, si ritrovano solo quando ne torna uno.
- Togliere non cancella cio che l'escluso ha gia copiato.

## Permessi
Un servizio e aperto a tutti i dispositivi della rete, oppure solo a quelli indicati (`esponi 8080 --a portatile`). Il permesso segue la chiave del dispositivo, non il nome. Cambiarlo chiude subito i collegamenti di chi lo perde; tolto l'ultimo autorizzato, il servizio si chiude.

## Guasti
| Cosa succede | Effetto |
|---|---|
| Tor bloccato o fermo | Ci si ferma e lo si dice. Mai collegamento diretto |
| Proprietario spento | La rete funziona, senza inviti ne rimozioni |
| Proprietario perso | Con la chiave di recupero se ne nomina un altro. Senza, si rifa la rete |
| Servizio irraggiungibile per 5 minuti | Si riaccende da solo |
| File interrotto | Dipende dal programma usato: Straylight non trasferisce ancora file da solo |

## Cosa protegge e cosa no
**Protegge:** contenuti, ingresso degli estranei, IP nascosto agli altri dispositivi.

**Non protegge:**
- da un dispositivo registrato infetto o malintenzionato;
- da un sito aperto da un altro dispositivo: nel browser normale puo scoprire il tuo IP. Va detto prima di aprirlo;
- da un servizio esposto che rivela da solo IP o nome del PC;
- dagli altri programmi del tuo PC, che possono usare le porte aperte su 127.0.0.1;
- dal fatto che si veda che usi Tor, ne da un avversario capace di osservare molta rete.

## Obiettivi da rifare a ogni versione
| Misura | Tipico | Caso peggiore |
|---|---|---|
| Da rete creata a dispositivo dentro | 20 s | 2 minuti, con avanzamento visibile |
| Ricollegamento | 2 s | 15 s |
| Messaggio, andata e ritorno | 0,5 s | 2 s |
| File da 10 MB | 1 MB/s | 0,4 MB/s |
| Rimozione, dispositivi collegati | 1 s | 3 s |
| Destinazioni fuori da Tor | 0 | 0 |

La prova delle fughe, con le sue controprove, diventa un test fisso.

## Prima versione
`crea`, `avvia`, `invita`, `entra`, `lista`, `togli`, `esponi`, `collega`, `password`, `recupera`. Solo Linux, solo riga di comando.
`avvia` va lasciato aperto: gli altri comandi parlano con lui.
Fuori: Ibrido, IP privati, Android, interfaccia grafica, invio di file, reti dove Tor e bloccato.

## Ancora aperto
- Con la difesa piena, 3 scaricamenti su 30 si sono quasi fermati (0 su 30 senza). Causa non accertata: forse nodi lenti, che questa difesa tiene per giorni.
- Rifare il percorso ogni pochi minuti, come propone uno studio: effetto non misurato nemmeno dagli autori. Solo come esperimento a parte.
- Le chiavi dei vecchi indirizzi restano nel deposito locale di Arti: non sono cancellate.
- Stabilita di un servizio Arti acceso per ore: **non provata**. C'e un riavvio automatico, ma non sappiamo se basta.
- Schema dell'invito e del numero di controllo: da far controllare per primo a chi fara la revisione esterna.
- In Arti i client autorizzati sono annunciati stabili, ma `arti-client` li tiene ancora tra le funzioni sperimentali.
- Batteria su Android, non misurata.
- Dispositivi su connessioni diverse, non provati.
- Nome: marchi e omonimi. `stray` e occupato su crates.io.
