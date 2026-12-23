# Misure

## Versione 0.2.0 — 23 dicembre 2026
**Quanto costa la difesa piena del percorso.** Versione 0.1.0 e 0.2.0 nello stesso momento, sullo stesso PC (`prove/velocita.sh`): 8 coppie di dispositivi per versione, un percorso nuovo a ogni giro.

| Cosa | Prima, tipico | Dopo, tipico |
|---|---|---|
| File da 3 MB (30 per versione) | 0,60 e 0,63 MB/s | 0,35 e 0,36 MB/s |
| Aprire una pagina (150 per versione) | 0,77 e 0,57 s | 0,99 e 0,89 s |
| Scaricamenti quasi fermi, non finiti in 60 s | 0 su 30 | **3 su 30** |

I due valori sono le due serie di prove. Il PC era occupato anche da altro, allo stesso modo per entrambe.

**Prova completa** (`prove/prova-tor.sh`), sul codice definitivo:

| Cosa | Esito |
|---|---|
| Dal codice a dispositivo entrato (due inviti insieme) | 8,2 e 8,5 s |
| Rimozione durante uno scaricamento | 0,51 s |
| Tutti con un indirizzo nuovo, vecchi spenti | 1,3 s |
| File da 10 MB di chi resta, durante il cambio | intatto, non interrotto |
| Servizio aperto solo a un dispositivo | l'altro resta fuori |
| Password sbagliata | nessuna rimozione |
| Dispositivo tolto | 0 rientri su 5 |
| Ritorno dopo un blocco di Tor | 5,6 s |
| Destinazioni fuori da Tor | 0 (circa 34.000 pacchetti) |

Una prima esecuzione dava le stesse risposte, ma segnava un errore per un controllo sbagliato nello script, poi corretto.

## Versione 0.1.0 — 23 dicembre 2026
Comando `stray` vero, Arti, tre dispositivi isolati sullo stesso PC (`prove/prova-tor.sh`), tre volte. L'ultima e sul codice definitivo.

| Cosa | Prova A | Prova B | Prova C |
|---|---|---|---|
| Avvio di Tor | 5,1 s | 2,1 s | 2,1 s |
| Dal codice a dispositivo entrato (due inviti insieme) | 6,0 e 22,8 s | 4,8 e 7,2 s | 4,4 e 7,5 s |
| Da `collega` al primo sito visto | 5 e 5 s | 0,7 e 9,6 s | **62 e 62 s** |
| Aprire una pagina, valore tipico (peggiore) | 0,8 s (1,0) | 0,4 s (0,6) | 0,7 s (0,8) |
| File da 5 MB | 0,47 MB/s | 0,77 MB/s | 0,45 MB/s |
| Rimozione durante uno scaricamento | 0,42 s | 0,53 s | 0,31 s |
| Ritorno dopo un blocco di Tor | 17 s | 7,6 s | 6,7 s |

I 62 secondi: dopo un invito Arti aspetta fino a un minuto prima di annunciare ai nuovi arrivati come raggiungere un dispositivo. Succede solo subito dopo un invito.
La velocita dei file e sotto l'obiettivo di 1 MB/s: manca ancora il secondo percorso.

Il tempo dell'invito comprende l'avvio di Tor sul nuovo dispositivo; la conferma e data subito dallo script.

In ogni prova: numeri di controllo uguali, file intatto, dispositivo tolto mai rientrato (5 tentativi), codice usato rifiutato, nessun collegamento con Tor bloccato, servizio riacceso da solo, nessuna destinazione fuori da Tor.

## Prova 0 — 23 dicembre 2026
Prototipo usa e getta. Un solo PC, dispositivi in ambienti di rete isolati, Tor vero, una sola connessione di casa.
Arti (`arti-client` 0.49) e tor ufficiale 0.4.8.16. Pochi campioni: valori **indicativi**. Tor cambia molto da un'ora all'altra.

| Cosa | Arti | tor ufficiale |
|---|---|---|
| Da rete creata a dispositivo dentro (3 prove) | 6, 13, 20 s | 11, 35, 113 s |
| Avvio di Tor, caso peggiore visto | 65 s | 125 s |
| Ritardo di un messaggio, andata e ritorno | 0,16-0,50 s, peggiore 0,8 s | 0,36-0,51 s, peggiore 3,6 s |
| Ricollegamento, valore tipico | 1,6-4,9 s | 0,9-2,0 s |
| Ricollegamento, peggiore | 43 s, piu 2 falliti su 80 | 7,3 s |
| Ripresa di un file dopo una caduta | 2,0 s | 1,1-1,5 s |
| Rimozione: da ordine a collegamento chiuso | 0,17 s | 0,17 s |

Nella riga dei ricollegamenti ogni colonna usa lo stesso Tor da entrambi i lati.

File da 10 MB, tutte le prove insieme (MB/s):

| Percorsi | Prove | Minimo | Tipico | Massimo |
|---|---|---|---|---|
| 1 | 8 | 0,34 | 0,56 | 1,67 |
| 2 | 7 | 0,51 | 1,13 | 1,90 |
| 4 | 7 | 0,43 | 1,14 | 2,11 |

Messaggi mentre passa un file (solo tor): 0,52-0,59 s sullo stesso percorso, 0,34-0,47 s su percorso separato.

Cosa abbiamo imparato:
- Due percorsi raddoppiano circa la velocita tipica; quattro non aggiungono nulla.
- Con la chiave di autorizzazione, Arti non riusa il percorso: ne costruisce uno nuovo a ogni connessione (visto nel registro e nel sorgente).
- Un servizio Arti acceso da 20-45 minuti e diventato a tratti irraggiungibile; uno appena avviato andava bene. Causa non accertata.
- tor ufficiale a volte resta fermo circa 2 minuti su un nodo di avvio che non risponde.

Prove non completate per tempo scaduto: 2 giri di file con Arti, 2 combinazioni della prova incrociata.

## Fughe di IP
- 53 registrazioni di rete, circa 354.000 pacchetti: nessuna destinazione che non sia un nodo Tor, nessun DNS. Escluso dal conteggio il traffico ICMPv6 locale del sistema.
- Tor bloccato all'avvio o a meta collegamento: solo tentativi verso nodi Tor, nessun ripiego.
- Pagina ricevuta dall'altro dispositivo: nessun IP, nome del PC o utente.
- Controprove: una connessione diretta, un DNS e un nome del PC fatti uscire apposta sono stati rilevati.

## Estranei (Arti e tor)
| Chi prova | Esito |
|---|---|
| Senza indirizzo (ne inventa uno) | Fuori: servizio non trovato |
| Con l'indirizzo | Fuori: Tor non rivela come raggiungerlo |
| Con l'indirizzo e la chiave Tor rubata | Fuori: arriva al servizio, che chiude senza rispondere |
| Dispositivo rimosso, con tutte le vecchie chiavi | Fuori: 0 rientri su 5 per ciascun Tor |
