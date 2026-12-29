# csed — kontekst dla agentów

## Cel projektu

`csed` jest eksperymentalnym edytorem tekstu w architekturze klient–serwer. Serwer jest właścicielem dokumentu i wykonuje operacje edycyjne oraz zapis na dysku. Klient odpowiada za interfejs, lokalny układ tekstu i wyświetlanie stanu otrzymanego od serwera. Nie przesyłamy obrazu pulpitu ani zdalnego okna.

Docelowo projekt ma umożliwiać pracę przez sieć, w tym przez SSH, oraz obsługę klientów na Linuxie i Androidzie. Obecna implementacja jest jedynie lokalnym prototypem do sprawdzenia architektury.

## Aktualny zakres prototypu

- Rust z asynchronicznym runtime Tokio.
- Serwer TCP nasłuchujący wyłącznie na adresach loopback; nie wolno wystawiać go publicznie.
- Klient CLI, nie graficzny edytor.
- Otwieranie pliku, wstawianie i usuwanie tekstu, zapis oraz numery wersji.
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

Offsety w operacjach `insert` i `delete` są bajtowymi offsetami UTF-8. Przed wykonaniem operacji serwer waliduje granice znaków UTF-8 i konwertuje je na indeksy znaków wymagane przez `ropey`.

## Uruchomienie

```sh
cargo run --bin csed-server -- 127.0.0.1:7878
```

W drugim terminalu:

```sh
cargo run --bin csed-client -- 127.0.0.1:7878
```

Polecenia klienta:

```text
open <path>
insert <byte-offset> <text>
delete <start-byte-offset> <end-byte-offset>
save
content
quit
```

Przykład: po otwarciu pliku o treści `ac` można wykonać `insert 1 b`, a następnie `content` i `save`.

## Testy i zasady pracy

```sh
cargo test --all-targets
cargo clippy --all-targets -- -D warnings
```

Nie dodawać publicznych listenerów, tuneli ani zewnętrznego dostępu do serwera prototypu. Zachować asynchroniczny model Tokio i autorytet serwera względem dokumentu. Nie rozszerzać zakresu o GUI, lokalne echo ani synchronizację wielu klientów bez osobnego uzgodnienia.
