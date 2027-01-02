# csed — kontekst dla agentów

## Cel projektu

`csed` jest eksperymentalnym edytorem tekstu w architekturze klient–serwer. Serwer jest właścicielem dokumentu i wykonuje operacje edycyjne oraz zapis na dysku. Klient odpowiada za interfejs i wyświetlanie stanu otrzymanego od serwera. Klient nie musi przechowywać edytowalnej kopii dokumentu. Nie przesyłamy obrazu pulpitu ani zdalnego okna.

Docelowo projekt ma umożliwiać pracę przez sieć, w tym przez SSH, oraz obsługę klientów na Linuxie i Androidzie. Obecna implementacja jest jedynie lokalnym prototypem do sprawdzenia architektury.

## Aktualny zakres prototypu

- Rust z asynchronicznym runtime Tokio.
- Serwer TCP nasłuchujący wyłącznie na adresach loopback; nie wolno wystawiać go publicznie.
- Klient CLI, nie graficzny edytor.
- Otwieranie pliku, edycja bajtowa i liniowa, zapis oraz numery wersji.
- Bufor dokumentu po stronie serwera oparty na `ropey::Rope`.
- Komunikacja asynchroniczna przez TCP i JSON Lines.
- Jedno aktywne połączenie klienta na raz; kolejne połączenia są odrzucane. Nie ma jeszcze broadcastu zmian między klientami.

Nie zaimplementowano jeszcze: GUI, lokalnego echo, kursora i zaznaczenia, undo/redo, reconnectu, pełnej synchronizacji, SSH, LSP, współpracy wielu użytkowników ani CRDT/OT.

## Struktura

- `src/document.rs` — dokument, `Rope`, wersje i walidacja operacji edycji.
- `src/protocol.rs` — wiadomości klient–serwer oraz kodowanie JSON Lines.
- `src/server.rs` — obsługa połączeń, otwieranie, edycja i zapis plików.
- `src/bin/server.rs` — uruchomienie serwera.
- `src/bin/client.rs` — interaktywny klient CLI.
- `tests/` — testy integracyjne.

## Protokół

Każda wiadomość jest jednym obiektem JSON zajmującym jeden wiersz. Wiadomości klienta: `open`, `edit`, `save`. Odpowiedzi serwera: `opened`, `changed`, `saved`, `error`. Każda wiadomość ma `request_id`; operacje na dokumencie mają `document_id` i `base_version`. Serwer odrzuca edycję na nieaktualnej wersji.

Warianty edycji:

- `insert`, `delete`, `replace` — istniejące operacje oparte na bajtowych offsetach UTF-8.
- `insert_line { at, text }` — wstawia linię na pozycji od zera; `at = 0` oznacza początek, a `at = line_count` koniec dokumentu.
- `delete_line { line }` — usuwa linię o indeksie od zera.
- `replace_line { line, text }` — zastępuje zawartość linii o indeksie od zera.

Operacje liniowe przyjmują tekst pojedynczej linii, bez znaków CR i LF. Serwer wykonuje je bezpośrednio na `Rope`. Przy wstawianiu i zastępowaniu zachowuje wykryty styl zakończeń linii; wstawienie na końcu nie wymusza końcowego znaku nowej linii, jeśli dokument go wcześniej nie miał. Operacje zwiększają wersję dokumentu po pomyślnym wykonaniu.

Otwarte pliki są identyfikowane przez parę `st_dev` i `st_ino` pobraną z metadanych otwartego uchwytu pliku. Ponowne otwarcie tego samego pliku, również przez hard link, zwraca istniejący `document_id` oraz aktualną treść i wersję z pamięci serwera.

## Uruchomienie

```sh
cargo run --bin csed-server -- 127.0.0.1:7878
```

W drugim terminalu:

```sh
cargo run --bin csed-client -- 127.0.0.1:7878
```

Polecenia klienta CLI:

```text
open <path>
insert <byte-offset> <text>
delete <start-byte-offset> <end-byte-offset>
save
content
quit
```

Klient CLI zachowuje dotychczasowe polecenia bajtowe. Operacje liniowe są dostępne przez protokół i bibliotekę dokumentu; nowy klient może wysyłać je bez przeliczania linii na bajtowe offsety.

## Testy i zasady pracy

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
```

Nie dodawać publicznych listenerów, tuneli ani zewnętrznego dostępu do serwera prototypu. Zachować asynchroniczny model Tokio i autorytet serwera względem dokumentu. Nie rozszerzać zakresu o GUI, lokalne echo ani synchronizację wielu klientów bez osobnego uzgodnienia.
