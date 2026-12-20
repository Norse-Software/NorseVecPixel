# Norse Vecpixel grensesnitt, norsk bokmål.
#
# Kilden er en-US.ftl: samme id-er, samme variabler. Se docs/LOCALISATION.md.
# Menyer og knapper bruker korte, vanlige ord; fagord følger det brukerne ser i andre
# programmer (lag, maske, pensel). En melding som mangler her vises på engelsk.

## Menylinje

menu-file = Fil
menu-edit = Rediger
menu-document = Dokument
menu-text = Tekst
menu-vector = Vektor
menu-pixel = Piksel
menu-layer = Lag
menu-view = Visning
menu-window = Vindu
menu-plugins = Programtillegg
menu-help = Hjelp
menu-folded = Meny

## Personaer

persona-vector = Vektor
    .description = Former, penner, tekst og farge: tegn og rediger vektorgrafikk.
persona-pixel = Piksel
    .description = Mal, retusjer, merk og filtrer piksler.
persona-layout = Oppsett
    .description = Sideoppsett: tekstrammer som flyter, tabeller, bilderammer, sider, malsider og PDF.
persona-effects = Effekter
    .description = Bevegelig grafikk: animer en hvilken som helst egenskap på en tidslinje, spill den av og eksporter bilder.

## Språk og retning

language-auto = Systemspråket
direction-auto = Følg språket
direction-ltr = Venstre mot høyre
direction-rtl = Høyre mot venstre

## Innstillinger

prefs-title = Innstillinger
prefs-page-general = Generelt
prefs-page-interface = Grensesnitt
prefs-page-performance = Ytelse
prefs-page-recovery = Gjenoppretting
prefs-page-folders = Mapper
prefs-page-pen = Penn og nettbrett
prefs-page-agents = Agenter
prefs-start-folders = Hvor Åpne- og Plasser-vinduene starter første gang, og Lagre og Eksporter:
prefs-open-from = Åpne fra
prefs-save-to = Lagre i
prefs-start-note = Etter det starter de der du sist var.
prefs-undo-steps = Angretrinn
    .tooltip = Hvor mange trinn Angre kan gå tilbake i hvert dokument
prefs-recent-files = Nylige filer
prefs-welcome-tour = Vis velkomstrunden ved oppstart
prefs-link-brush = Koble penselstørrelsen mellom verktøy
    .tooltip = Pensel, Viskelær, Klone, Reparer og retusjeringsverktøyene bruker én størrelse. Av: hvert verktøy beholder sin egen størrelse, som resten av penselen.
prefs-resampling = Omsampling
    .tooltip = Hvordan piksler blandes når en transformasjon brukes for godt og når et bilde endrer størrelse
prefs-own-file-windows = Bruk programmets egne filvinduer
    .tooltip = I stedet for systemets filvelger
prefs-interface-scale = Skalering av grensesnittet
prefs-look = Utseende
prefs-look-note = System følger skrivebordets lyse eller mørke innstilling.
prefs-colours = Farger
prefs-colours-note = Høy kontrast har et eget sett med farger.
prefs-layout = Oppsett
prefs-text-rendering = Tekstgjengivelse
    .tooltip = Hvordan bokstavene i menyer, paneler og knapper tegnes (dokumenter påvirkes ikke)
prefs-tooltip-delay = Forsinkelse for verktøytips
prefs-view-note = Linjaler, rutenett og festing finner du i Visning-menyen.
prefs-language = Språk
    .tooltip = Språket i menyer, paneler og knapper. Dokumentene endres ikke.
prefs-direction = Tekstretning
    .tooltip = Høyre mot venstre flytter verktøykolonnen og panelene til den andre siden og lar rader gå fra høyre.
prefs-language-note = Et språk som ikke er ferdig viser engelsk for teksten som mangler.

## Nytt dokument

newdoc-title = Nytt dokument
newdoc-subtitle-start = Fortsett der du slapp, eller velg en størrelse for å begynne
newdoc-search = Søk i størrelser
newdoc-search-name = Søk
newdoc-custom-size = Egendefinert størrelse
newdoc-orientation = Retning
newdoc-portrait = Stående
newdoc-landscape = Liggende
newdoc-units = Enheter
newdoc-resolution = Oppløsning
newdoc-page-size = Sidestørrelse
newdoc-width = Bredde
newdoc-height = Høyde
newdoc-keep-proportions = Behold proporsjonene når en side endres
newdoc-colour-format = Fargeformat
newdoc-colour-profile = Fargeprofil
newdoc-transparent = Gjennomsiktig
newdoc-transparent-name = Gjennomsiktig bakgrunn
newdoc-save-size-as = Lagre denne størrelsen som
newdoc-preset-name = Navn på forhåndsvalg
newdoc-save-preset = Lagre i Mine forhåndsvalg
newdoc-create = Lag dokument
newdoc-cancel = Avbryt
newdoc-size-line = { $width } x { $height } px   ({ $megapixels } megapiksler)
newdoc-pages-note = Sider, marger og utfall settes opp i Sider-panelet når dokumentet er åpent.

## Statuslinje

status-gpu = GPU: { $name }
status-bits-16 = 16 bit
status-bits-32 = 32 bit
status-hdr-exposure = HDR-eksponering
    .tooltip = Eksponering for å se på bildet; selve bildet endres ikke
status-rotation-name = Lerretets rotasjon, klikk for å nullstille
status-rotation-tip = Visningen er snudd. Klikk for å snu den tilbake til 0°{ $shortcut }
status-agents = Agenter { $count }
    .name = Agenter
    .tooltip = Agenter kan styre dette programmet. Klikk for å se hva de gjorde eller for å stoppe dem.
status-canvas-too-large = Lerretet er for stort (mer enn 200 000 px per side)
status-long-canvas = Langt lerret: vist med { $percent } av størrelsen, zoom inn for hver piksel
status-layers-too-large = { $count ->
    [one] { $count } lag er for stort til å vises
   *[other] { $count } lag er for store til å vises
}
status-gpu-over-budget = GPU-minnet er over grensen
status-mask-view = MASKEVISNING
status-navigation-hint = Rull for å panorere · Ctrl+rull for å zoome · Midtre eller høyre knapp drar lerretet

## Effekt-tidslinje

timeline-empty = Åpne eller lag et dokument for å animere det.
timeline-to-start = Gå til starten av arbeidsområdet
timeline-prev-key = Forrige nøkkel
timeline-prev-frame = Forrige bilde
timeline-play = Spill av
timeline-pause = Pause
timeline-play-tip = Spill av eller pause (mellomrom)
timeline-next-frame = Neste bilde
timeline-next-key = Neste nøkkel
timeline-to-end = Gå til slutten av arbeidsområdet
timeline-frame-prefix = Bilde{ " " }
timeline-current-frame = Gjeldende bilde
timeline-loop = Gjenta
timeline-loop-name = Gjenta avspillingen
timeline-autokey = Autonøkkel
    .tooltip = Når den er på, lager en endring av en egenskap ved avspillingshodet en nøkkel
timeline-ease = Myk
timeline-ease-tip = Myk start og slutt på de valgte nøklene (F9)
timeline-fps-name = Bilder per sekund
timeline-duration-name = Varighet i sekunder
timeline-real-fps = { $fps } b/s vist
timeline-stop = Stopp
timeline-stop-name = Stopp skriving av bilder
timeline-writing = Skriver bilde { $done } av { $total }
timeline-render = Render...
timeline-render-name = Åpne renderkøen
    .tooltip = Videoer, animerte bilder og bildeserier fra tidslinjen
timeline-add-sound = Legg til lyd...
timeline-add-sound-name = Legg til en lydfil ved avspillingshodet
    .tooltip = WAV, FLAC, Ogg Vorbis eller MP3; spilles av med tidslinjen og kommer med i videoer
timeline-ram-preview = RAM-forhåndsvisning
timeline-ram-empty = Beholder bildene i arbeidsområdet på grafikkortet slik at avspillingen viser hvert bilde
timeline-ram-kept = { $count ->
    [one] { $count } bilde beholdt på grafikkortet
   *[other] { $count } bilder beholdt på grafikkortet
}
timeline-export-frames = Eksporter bilder...
timeline-export-frames-name = Eksporter arbeidsområdet som PNG-bilder
    .tooltip = Skriver hvert bilde i arbeidsområdet som en nummerert PNG-fil
timeline-more = Mer...
timeline-more-name = Flere tidslinjekommandoer
    .tooltip = Eksporter bilder, legg til lyd og RAM-forhåndsvisning (raden er for smal til dem)
timeline-simple = Enkel
timeline-pro = Pro
timeline-layout-name = Enkel eller Pro-oppsett
    .tooltip = Pro legger til grafvisningen
timeline-view-graph = Graf
timeline-view-keys = Nøkler
