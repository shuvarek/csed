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

## Uzgodniony kierunek: lokalne echo i ograniczona kolejka

Lokalne echo jest pożądane, ale **nie zmienia modelu 2 w model 3**. Serwer nadal jest jedynym autorytatywnym właścicielem dokumentu i wykonuje zatwierdzane operacje edycyjne. Klient nie staje się niezależnym silnikiem edycji ani źródłem prawdy.

- Po wprowadzeniu znaku klient powinien pokazać go natychmiast, bez oczekiwania na odpowiedź serwera.
- Klient może utrzymywać potwierdzony stan potrzebny do renderowania oraz krótkotrwałą projekcję zmian oczekujących na potwierdzenie. Projekcja służy lokalnemu echo; nie jest autorytatywną kopią dokumentu.
- Operacje nadal wykonuje i zatwierdza serwer. Po potwierdzeniu klient uzgadnia projekcję z nowym stanem serwera.
- Nie należy tworzyć nieograniczonej kolejki. Buforowanie po stronie klienta ma być możliwie małe i ograniczone.
- Należy zbadać łączenie sąsiadujących operacji, np. serii kolejno wpisywanych znaków, w niewielkie paczki. Nie wolno jednak wprowadzać odczuwalnego opóźnienia tylko po to, aby zebrać paczkę.
- Kolejność operacji musi być zachowana. Trzeba określić zachowanie przy przeciążeniu, odrzuceniu operacji lub konflikcie wersji.
- Potwierdzone operacje można usunąć z kolejki dopiero po jednoznacznym potwierdzeniu ich wykonania przez serwer.
- Należy rozważyć identyfikatory operacji, aby ponowienie żądania nie spowodowało dwukrotnego zastosowania tej samej zmiany.

To są wymagania do zbadania i zaprojektowania, a nie polecenie natychmiastowej implementacji. Szczególnie należy ocenić, czy lokalne echo da się osiągnąć niewielką projekcją oczekujących operacji, bez budowania po stronie klienta pełnego silnika edycji.

## Duże dokumenty i pamięć klienta

Mała kolejka nie oznacza automatycznie małego zużycia pamięci. To dwa osobne zagadnienia.

Celem jest umożliwienie wygodnej pracy także z dużymi dokumentami. Należy zbadać:

- Czy klient musi pobierać cały dokument, czy może otrzymywać tekst fragmentami.
- Jak pobierać zakresy tekstu potrzebne do lokalnego układu i renderowania widocznego obszaru.
- Jak obsłużyć przewijanie, skoki do pozycji, wyszukiwanie i pozycjonowanie kursora, jeśli klient nie ma całego dokumentu.
- Jak serwer może udostępniać szybkie indeksowanie pozycji i zakresów.
- Jak ograniczać pamięć zajmowaną przez lokalną kopię oraz projekcję niepotwierdzonych zmian.

Nie zakładać, że renderowanie fragmentami będzie automatycznie prostsze lub zawsze lepsze. W pierwszym prototypie pełne pobranie dokumentu może być najprostszym rozwiązaniem; należy jednak zmierzyć jego koszt i nie projektować protokołu tak, aby późniejsze pobieranie fragmentów było niemożliwe.

## Kursor, zaznaczenie i renderowanie

Kursor, zaznaczenie, przewijanie i inne szczegóły widoku są przede wszystkim lokalnym stanem interfejsu. Klient nie musi przesyłać każdego ruchu kursora do serwera.

Klient wykonuje lokalny układ tekstu, więc może przeliczać kliknięcie myszy na pozycję w dokumencie. Serwer musi otrzymywać pozycje i zakresy potrzebne do wykonania operacji tekstowych, ale nie musi znać rozmiarów okna, fontów ani szczegółów lokalnego renderowania.

Należy zachować jednoznaczną konwencję pozycji w protokole. Obecny prototyp używa bajtowych offsetów UTF-8; trzeba sprawdzić, czy jest to odpowiednia konwencja również dla kursora, zaznaczenia i operacji edycyjnych, oraz konsekwentnie obsługiwać granice znaków Unicode.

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

Nie dodawać publicznych listenerów ani zewnętrznego dostępu do serwera prototypu. Zachować asynchroniczny model Tokio i autorytet serwera względem dokumentu.

Lokalne echo i ograniczone buforowanie są uzgodnionym kierunkiem projektowym do analizy. Nie oznacza to zgody na samodzielne rozpoczęcie większej implementacji: przed zmianami architektury lub dodaniem GUI należy przedstawić użytkownikowi propozycję i uzyskać akceptację. Nie rozszerzać zakresu o pełną edycję offline, synchronizację wielu klientów, CRDT/OT, LSP ani inne funkcje bez osobnego uzgodnienia.
