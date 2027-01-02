# BlindRadio

Screen-reader-first internet radio for Windows, with the whole interface usable from the
keyboard and every message spoken through your screen reader.

## Getting started

On Apple silicon Macs, open `BlindRadio.dmg` and copy BlindRadio to Applications.
BlindRadio has an ad hoc signature and isn't notarized by Apple, so macOS may
block the first launch. If macOS cannot verify the developer, you can choose
Open Anyway in System Settings > Privacy & Security after trying to open BlindRadio.
Do this only if you trust the source and have checked the download. If macOS reports
damage, stop and check the file. See [Apple's guide to security alerts](https://support.apple.com/en-us/102445).

On macOS and Linux, opening BlindRadio again brings the running copy to the front.
After a restart, you can reopen BlindRadio without removing old lock files or changing your settings.

The Linux AppImage requires glibc 2.35 or newer (Ubuntu 22.04 or equivalent) and GTK 3.
It includes TIFF, JPEG and their image codec libraries; separate codec packages are not needed.

Start BlindRadio: focus lands on the Stations dial, and the first station plays. With the dial
empty, focus is on Play.

- Ctrl+P or Space on a list play or pause, Ctrl+S stop, Ctrl+M mute, Ctrl+Up and Ctrl+Down volume.
- Ctrl+D adds or removes the focused station from Favorites.
- F1 opens this guide.

Your favorites, settings and collections live in `%APPDATA%\BlindRadio`. Run the app from a
folder containing a `data` folder and it uses that folder instead, which is how the portable
copy keeps its own settings.

## Dial tuning

Every station list tunes as you move: arrowing, a letter jump, Home and End all play the station
under focus at once, with no speech beyond your screen reader's own. Opening a list lands on a
station and plays it.

- Letters jump to the next name starting with that letter.
- Enter plays the focused station — always, even the one already playing: it reconnects, so after editing a station's URL, Enter on it hears the new address at once. Enter also starts a new time-shift buffer, and so does moving away from a station and back. When a station reconnects by itself, it keeps its buffer.
- Volume moves in one-percent steps, from silent to 200%: Volume Up and Down and the slider's arrow keys change it by 1, Page Up and Page Down by 10, and Volume Up 5% and Volume Down 5% (Ctrl+Shift+Up and Ctrl+Shift+Down) by 5. Past 100% is boost for quiet stations, amplified like VLC's; loud passages can distort up there. Volume is remembered per station: the level you set while a station plays is the level it starts at next time. A station you have never set a level on uses the current volume.
- Delete removes it from that list.
- Alt+Up and Alt+Down reorder where the list allows it.
- The Applications key opens the station's menu.

Stations > Move to Playing Station reveals and focuses the station that is playing without
restarting it. Previous Station, Next Station, the favorite shortcuts, and playback from
Browse, Favorites or Recently Played also select the playing station in the main tree.
A station no list holds, such as an opened URL or a search result, plays without a row there.
Focus stays on the row you were on, and until you move, commands such as Add to Favorites act
on the playing station. Move to Playing Station then says the station is in no list.

Stations > Play Random Station plays any station from the tree, or from what the Filter box
leaves in it, other than the one playing. It has no key until you give it one in File >
Keyboard Shortcuts.

Stations > Hide Stations in the Main Window hides the station tree and its Filter box,
leaving now playing, the playback buttons, Volume and the message line; choose it again
to bring them back. While they are hidden, focus rests on the Play button and every
shortcut works as before: Play/Pause, the favorite and Previous or Next Station keys,
recording, volume, timers and the rest. Starting BlindRadio with them hidden puts
focus on the Play button as well, without announcing a hidden station. Station changes
while hidden appear as the current selection when you show the tree again.
The choice is remembered when BlindRadio closes.
It has no shortcut of its own; give it one in File > Keyboard Shortcuts.

## Searching

Ctrl+F opens Search: Name, Genre, Country and Language. Every box starts on Any. Enter in the
Name box starts the search. The best match comes first and plays: a station with exactly the name you
typed, then names that begin with it, then names that contain it. Popular stations come first
among equals. Words such as FM and Radio count little, so slam fm also finds SLAM!. More results are
added while you listen, each in its place, and you stay on your station. Home goes to the
best match. When every directory is done, BlindRadio says how many results there are.
The Name box keeps your last 10 names: Down goes through them and Enter searches again.
Clear Recent Searches forgets them.
For a sound when a search or a page scan is done, turn on Play a Sound When a Search Is Done in
Settings, General.

Search combines Radio Browser, TuneIn, iHeartRadio, Icecast, SHOUTcast, Internet-Radio,
IPRD, Radio.net, Live365, Moondust, Online Radio Box, Locus Sonus, radio receivers and the curated networks. Genre, Country and Language filters apply to Radio
Browser; Icecast also matches Genre when a Name is given. Other directories use the Name
box. With Name empty, only Radio Browser searches the selected filters. A directory that
fails or takes too long is skipped so the others can still return results. Some directories
publish one big list. Opening Search gets those ready, so the first search does not wait for them.

TuneIn lists some stations it says will not play here. They stay in the list with TuneIn's
reason beside the name, and BlindRadio still tries them when you play one. If it fails, the
message gives that reason, such as Not available in your country.

A station is listed only if every word in the Name box is in its name, genre or call sign.
Case, accents and spaces do not matter: serrebiradio finds Serrebi Radio, and radio finds
Rádio. A word must start or end a word in the station's name, so cknw does not find
BlacknWhita. Numbers are not spelled out: radio 1 does not find Radio One.

## Browsing

Ctrl+G opens Browse with Directories, Networks, Radio Receivers, Collections and Custom Stations. Directories
holds the BlindRadio Directory, Radio Browser, TuneIn, iHeartRadio, Icecast, SHOUTcast,
Internet-Radio, IPRD, Recommended Radio Streams,
Radio.net, Live365, Moondust, Online Radio Box and the Locus Sonus Soundmap.
The Soundmap carries live environmental audio. Credit [Locus Sonus Vitae](https://locusonus.org/)
if you reuse its sounds. Moondust is the open station dataset from
12moon commons (CC0), read live from its GitHub repo and filed by country; its streams are
published unchecked, so a silent one may be dead at the source. Search covers every country: it
keeps a copy of the whole dataset, about 10 MB to download, and checks for a newer one once a day. The BlindRadio Directory is the community's own submitted stations,
kept as playlist files in the BlindRadio-directory repository on Forgejo at git.serrebiradio.com: each file is a
folder (a country or a category), each playlist's groups are its subfolders, and the
app reads the repository live, so new
submissions appear in Browse without an app update;
Networks holds the curated networks. Right opens a folder, Left closes it, and a folder
that is still loading says
`Loading`. Enter on `Load More` loads the next page.
Shift+Up and Shift+Down move the focused row among its own kind on its level: a folder
among the folders, a station among the stations, a collection among the collections
(Alt+Up and Alt+Down work too). Rows in
Collections or Custom Stations move in your library itself — a pasted or new station
lands last in its folder, and Shift+Up walks it up into place; Custom Stations stays
ahead of the other collections wherever they list together. A directory folder keeps
the order you give it, remembered between sessions, since the directory's own order is
not yours to change, and a directory's stations keep the source's order. The four top
rows move the same way.
A playlist's or folder's name shows how many stations live under it — English 24,
Misc 15 — in Browse and in the main window's list alike; a remote directory's name
stays bare, since its full count is not known until every level under it has loaded.
Paste Station on a playlist or folder row puts the clipboard station at that row's own
level, beside its folders: a station copied or cut out of a subfolder can be pasted
straight into the parent playlist, without a subfolder having to hold it. A new
station's destination picker offers every playlist itself as well as its folders.
Ctrl+V pastes where you are standing, in Browse and in the main window alike: on a
folder or playlist row, into that row's level; on a station, beside it. Cutting a
station and pasting it where a copy of it already lives completes the move instead of
refusing: the source copy goes away and the station stays filed where it already was. The main window's list takes
the new order immediately, and Browse updates after a paste without reopening it.

Folders copy, cut and paste whole, subfolders and stations with them, in Browse and in
the main window alike. Ctrl+C or Ctrl+X on a folder row, or Copy Folder and Cut Folder in
its context menu, puts the folder on the clipboard; a collection's own row copies and
cuts the same way, and Custom Stations itself only copies. Ctrl+V, or Paste Folder Here,
puts the folder on the level of the row you stand on: beside a folder row, or in a
station's own list. On a collection row — Custom Stations, any other collection, or
Browse's Collections header — that level is the collections themselves, so the folder
becomes a collection of its own, listed right after that row. To bring a folder out of
Custom Stations to the top of the main window's All Lists view, cut it, press Left to
reach Custom Stations, and paste. Paste Folder Inside, on a folder or collection row,
puts it inside that row instead. A cut folder leaves its old place when it is pasted.
A folder pasted where one of the same name already is merges into it. A folder cannot be
pasted inside itself, and a cut folder that changed before the paste asks to be cut again.
Shift+Up and Shift+Down on a folder row move it with everything inside it.

Delete on a station in Collections or Custom Stations removes it from that
collection. Delete on a folder there, or on a collection itself, removes it too — after
asking, and naming how many stations go with it; a directory's folders are the directory's
own and cannot be deleted. Custom Stations deletes the same way, empty or not, and comes
back by itself the next time you add a custom station or import a playlist into it. A folder in Collections or Custom Stations also
renames and deletes from its context menu (Rename, Delete), at any depth; a remote directory's
folders are the directory's own and cannot be renamed. New Folder, on a
collection's name or inside one of its folders, creates a folder there — the
way to make a home for stations someone suggests for a playlist.

Icecast offers All Stations and By Genre. Its live directory stays cached for fifteen
minutes. SHOUTcast offers Top Stations and By Genre. Internet-Radio offers Featured
Stations and By Genre. IPRD offers By Country and By Genre, its hundred most used genres;
its catalog downloads the first time you open it or search, and stays cached for an hour.
Recommended Radio Streams offers one folder per category, read live from its GitHub
repository, and is not part of Search. Radio.net offers Top Stations, Local Stations, By
Genre, By Country, By Language and By Topic. TuneIn offers Local Radio, Music, Talk, Sports
and By Location. iHeartRadio offers All Stations, Genres and By City. Live365
offers one folder per genre, with its sub-genres inside. Online Radio Box offers By Genre and
one folder per region of the world, with that region's countries inside. Radio
Browser offers By Genre, By Country, By Language, By State and Top Stations. A listed station may be offline or unavailable in your region.

Networks is sorted by language: Chinese, Czech, Danish, Dutch, English, Estonian, Finnish, French, German, Italian, Japanese, Norwegian, Polish, Portuguese, Romanian, Russian, Spanish and Swedish.
Italian holds RAI, Radio 105, Virgin Radio Italia, R101, Radio Monte Carlo, Radio Subasio, United Music, Radio Deejay, Radio Capital, m2o, RTL 102.5, RDS, RSI, Radio Italia, Radio 24, Radio Maria, Radio Vaticana Italia, Radio InBlu2000, ACI Radio, Radio Kiss Kiss, Radio Radicale, Radio Sportiva and LatteMiele. RSI is the Swiss broadcaster in Italian.
German holds Deutschlandfunk, the ARD broadcasters (BR, hr, MDR, NDR, Radio Bremen, rbb, SR, SWR and WDR), ORF from Austria, SRF from
Switzerland, and RADIO BOB!, Klassik Radio, sunshine live, 80s80s, 90s90s, bigFM, Hit Radio FFH, Absolut Radio, Antenne Bayern, Rock Antenne.
Under German, open Sportschau live – 1. Fußballbundesliga or Sportschau live – 2. Fußballbundesliga.
Choose Konferenz for coverage across matches or Spiel 1 through Spiel 9 for individual matches.
You can also search for Sportschau to find all 20 streams.
Dutch holds NPO, Qmusic, Radio 538, Radio 10, Sky Radio, Radio Veronica, SLAM!, KINK, 100% NL, Sublime, BNR Nieuwsradio, Groot Nieuws Radio, Grand Prix Radio, VRT and Joe. VRT and Joe are from Belgium.
Danish is DR, Norwegian NRK, Finnish Yle, Portuguese RTP and Czech Český rozhlas, with their regional channels.
Swedish is Sveriges Radio: its national channels and local P4 stations. English holds the English-language
broadcasters and internet networks, among them BBC, NPR, CBC, ABC Australia, RTÉ, RNZ, KCRW, WNYC,
181.fm, .977, Big R Radio, 1.FM, Global, Heart, Smooth, LBC, Virgin Radio UK, Triple M, NZME, SABC,
K-LOVE, Pacifica, Nightride FM, Power Hitz, WHFF, Radio Paradise, NTS and WFMU, and the services for
blind listeners: ACB Media, Mushroom FM, Vision Australia Radio, The Global Voice, Radio Udaan,
Treehouse Radio, Dodge Radio, 2020 The Beacon, AMI Audio, RNIB Connect Radio, NFBRN, WRBH and
Double Tap Live. It also holds BFBS, Nation Radio, CBN Radio, UrbanRadio.com, World Radio Network and
WWCR. French holds Radio France, Radio-Canada and RTS from Switzerland, Romanian holds Radio România, Spanish RNE, Chinese RTHK, Estonian ERR and Japanese J1 Radio. Russian holds Radio Record. Polish holds Polska (rstreams.ovh), the licensed Polish
stations on air, grouped as their author groups them: Akademickie, Lokalne, Ogólnopolskie,
Radio publiczne, Lokalne stacje radia publicznego and Wyznaniowe. Its list is one file its author
updates every month or two. BlindRadio keeps a copy and downloads the file again only when it
has changed. Search finds its stations by name. To ask for another network, open an issue on GitHub.

The `Sort` choice at the top orders station lists: the API default, name, votes, clicks,
click trend, bitrate, codec, country, state, language, tags and more, with `Reverse` for
the other direction. Changing it loads the Radio Browser branches again in the new order.

Icecast, SHOUTcast and IPRD order by name, bitrate, codec, genre and URL. SHOUTcast also
orders by listeners, which is what Votes, Clicks and Click trend use for it. A field a
directory does not publish, or a list where every station is equal, keeps that directory's
own order. Internet-Radio, TuneIn, iHeartRadio and Networks have no ordering.

## Radio receivers

Press Ctrl+G and choose Radio Receivers.
Choose what you want to hear, then a country and a receiver.

- FM Radio: FM broadcast stations.
- FM Radio You Can Tune: only FM receivers that let any listener change the frequency.
- AM and Shortwave: long wave, medium wave and shortwave, up to 30 MHz.
- Digital Radio (DAB): receivers set up for DAB. Not every one can decode it.
- Aircraft, Marine and Two-Way (VHF and UHF): live talk, also amateur radio. Expect long silences.

Each folder is sorted by country. A receiver that does several things is in several folders. The
receivers come from five networks: FM-DX, KiwiSDR, UberSDR, OpenWebRX and SpyServer. BlindRadio asks
some of them first whether they can be used, so a country can take up to 3 seconds to open, or be
empty. Digital Radio asks all of them and can take up to 12 seconds the first time.

Play one like any station. The title is the frequency, or on FM the station's name and radio
text. Search finds them by name or place. You can also paste the address of a receiver's page
into Open URL or Add Custom Station, or the address of a SpyServer, such as sdr://example.com:5555.

Playback, Tune Receiver (Ctrl+Shift+T) opens while a receiver plays. From Browse, Search or another
list it opens over that window, and Escape goes back there:

- Band (OpenWebRX): the bands its owner set up. Pick one, then press Enter or Tune. This changes the
  band for everyone on the same radio, and the list says how many others are on the receiver. Some
  bands are locked by the owner. Changing often makes BlindRadio wait up to 10 seconds, because
  receivers block listeners who hurry.
- Program (digital radio): the stations in this DAB block. It appears once they are received.
- Frequency: Up and Down move one step and tune at once. Or type a frequency and press Enter.
  It is in kHz on shortwave and in MHz on FM and above. You can also type the unit, such as 981 kHz.
  On FM-DX the name of this box says how many others are listening.
- Tune: applies what you typed or picked here. When you changed nothing, it looks for the best spot of
  the station you hear: it tries a little to each side, up to 5 kHz on AM and shortwave and 100 kHz on
  FM, and stays where the station is strongest. It says the frequency, or that you were there already.
  It takes 6 to 20 seconds; press Tune again to stop it and go back. On AM the sound is muffled
  meanwhile, because the filter is closed to find the carrier. In LSB, USB and CW it goes by how loud the
  voices or signals are, so it is only a help there. On FM-DX and SpyServer everyone hears it.
- Seek Down and Tune, Seek Up and Tune (all but digital radio): go to the next station, stop on it and say its frequency.
  On FM a station counts when the receiver hears it in stereo or reads its RDS. Otherwise, and always
  on AM, shortwave and narrow FM, it counts when it is much stronger than the band around it: the seek
  goes one step past it to be sure, and comes back. So it can stop on noise, or pass a weak station.
  It moves by the usual channels of the band and mode, whatever Step says. Press again to stop sooner. A seek covers at most 2 MHz in most countries
  (4 MHz in the Americas) on FM, or 60 channels elsewhere, and goes slowly, because receivers block listeners who sweep the band. On
  FM-DX and SpyServer everyone listening hears it.
- Step: how far Up and Down move. Automatic follows the band, such as 9 or 10 kHz on medium wave,
  100 kHz on FM, and the odd tenths, such as 98.5 and 98.7, on FM in the Americas.
- Mode: AM, LSB, USB, CW and others. FM-DX and SpyServer have none. See Which mode to use, below.
- Frequency Directory (KiwiSDR, UberSDR, and OpenWebRX below 30 MHz): what to listen to. See below.
- Receiver Chat (where the owner has one): write to the other listeners. See below.
- More Controls shows the next ones, where the receiver has them:
- Filter Width in kHz (not on SpyServer): how much of the band you hear. Narrow it to cut
  out a station next to yours, widen it for a fuller sound. Pick a usual width for the mode with
  Down, or type one and press Enter. Automatic is the mode's own width, and a new mode goes back to it.
  On FM-DX it changes the sound for everyone listening, and takes effect when you press Tune.
- Low Cut and High Cut in Hz (KiwiSDR, UberSDR, OpenWebRX): the two ends of the filter, counted from
  the frequency, so you can move one and keep the other. Below the frequency the number is
  negative: LSB is about -2700 to -300. Type a number and press Enter.
- Antenna and the tuner's own filters (FM-DX, where the owner allows it): these too are for everyone.
- Squelch (OpenWebRX): silence while the signal is weaker than the level you pick, so you hear
  only the calls and not the noise between them. A level nearer zero needs a stronger signal.
- Text Decoder (OpenWebRX): turns Morse code, RTTY and PSK31 or PSK63 into text, which appears in
  Decoded Text, last in the window before the buttons. The list has the decoders this receiver offers.
  Tone to Decode is the pitch of the signal you want, 1000 Hz at first: tune until the
  signal sounds at that pitch, or type its pitch and press Enter. A weak signal gives wrong letters.
- Force Mono for Everyone Listening (FM-DX, where the receiver has it): less hiss on a weak
  station. It changes the sound for all its listeners.
- Details: the frequency, station, signal, stereo, other listeners, and the range its owner allows.
  On FM-DX also the station code and how far away the transmitter is.
- Add Frequency to Favorites saves the receiver on the frequency it is on. Playing it later opens there.
- Add Frequency to Main Channel List saves it the same way, at the end of the list the main window
  shows. When that is all playlists at once, it goes to Custom Stations.
- Copy Stream URL (Ctrl+U) copies an address that opens the receiver on the frequency it is on. Paste it
  into Open URL, Add Custom Station or Edit Station, here or on another computer with BlindRadio.
- A saved FM-DX receiver goes to its frequency only when nobody else is listening, because that
  changes it for everyone. Otherwise you hear what they have on, and can tune it yourself.

Automatic steps on a KiwiSDR follow the channels its owner has set for each band.
When you play another KiwiSDR or UberSDR, it starts on the frequency you were on.

### Frequency Directory

Tune Receiver, Frequency Directory lists what is scheduled on the frequencies your receiver covers.
At first it holds what is on now. Clear Only What Is On Now to see everything.

Type in the search box and press Enter: part of a station, language, country or target area, a
frequency in kHz, or a range such as 9400-9900. Several words must all fit, such as english africa.
Then choose a result and press Enter or Tune. The receiver goes there in the right mode, and Tune
Receiver stays open. Times are in UTC.

A schedule says what is sent, not what you will hear: that depends on the time of day and how far
away the transmitter is. Try a receiver nearer to it, or another one.

The schedules are the work of Eike Bierwirth, EiBi (www.eibispace.de), who shares them freely.
BlindRadio gets them when you first open the directory, and looks for new ones once a day at most.

### Receiver Chat

Some FM-DX, OpenWebRX and UberSDR receivers have a chat. Tune Receiver, Receiver Chat opens it. The
button is there only where the receiver's owner has turned the chat on. KiwiSDR and SpyServer have none.

- Message List: what was written, newest last. FM-DX and UberSDR also show some older messages.
- Your Name: BlindRadio remembers it for every receiver. UberSDR takes up to 15 letters and digits, so
  it can be shortened there.
- Message: type and press Enter or Send. You hear Message sent once the receiver has it. If the
  receiver refuses it, you hear why, and the text is back in the box.
- Ask to Tune: type a frequency, and BlindRadio writes a polite request into the message box. Change it as you
  like, then press Send. UberSDR does not have this button, because everyone tunes alone there.

Everyone on the receiver can read your messages and your name, and the owner may keep them. BlindRadio
sends nothing by itself. On a receiver that does not let you tune, Ctrl+Shift+T opens the chat at once,
so you can ask someone who may tune it.

New messages are spoken while the receiver plays, also when the window is closed. To stop that, clear
Announce Receiver Chat Messages on the General tab of Settings. Your Name on Radio Receivers is there
too. KiwiSDR receivers show that name in their list of listeners, from the next time you play one.

### Which mode to use

- AM: broadcast stations on long wave, medium wave and shortwave, and aircraft.
- Synchronous AM (KiwiSDR, UberSDR): the same stations, steadier when the signal fades.
- USB: amateur radio on 14 MHz and up, ships, aircraft over the oceans, and most data signals.
- LSB: amateur radio below 10 MHz.
- CW: Morse code.
- Narrowband FM: two-way radio and amateur repeaters, mostly above 30 MHz.
- Wide FM: FM broadcast stations. Some receivers also offer it in stereo.
- Digital radio (DAB): on a DAB band only.

If a voice sounds like a duck, change between USB and LSB, or tune in small steps.

An FM-DX receiver is one radio shared by everyone listening to it. Tuning it changes what they
all hear, so check the number of other listeners first, and expect others to tune it while you
listen. While Tune Receiver is open, BlindRadio says where it moved. BlindRadio never tunes one
unless you ask. Where the owner does not let listeners tune, Tune Receiver says what is on, and opens the chat if there is one. A SpyServer is shared in the same way, and does not say how many others are listening. On KiwiSDR and UberSDR you tune only for yourself.
On OpenWebRX you tune for yourself within a band, and choosing another band moves everyone on that
radio. When you play one from a folder, BlindRadio changes its band for you only if nobody else is
listening. Otherwise choose the band in Tune Receiver.

Receivers have few places. BlindRadio connects only to the one you play, and leaves out
KiwiSDRs whose owners allow only their own web page and UberSDRs that check for robots. Full means every place is taken, and some
owners limit how long you can listen.

## Favorites and recently played

Ctrl+B lists Favorites as a tree: the root list plus folders you make with New Folder, such as
News, Music or BBC. Remove, Move Up, Move Down and Export work on stations and folders alike,
Shift+Up and Shift+Down move the focused station or folder. A station's context menu offers
Play, Copy Stream URL, Station Info, Open Website, Copy Station, Cut Station, Paste Station and Delete, and
moves it into another folder. Ctrl+H lists Recently Played.
On the main window, Alt+1 to Alt+0 play favorites one to ten.

### Favorites on several devices

BlindRadio can keep Favorites the same on all your computers and Android devices. It needs a folder that
something else already copies between them, such as Syncthing, Seafile, Dropbox or a network drive.
In Settings, General, put that folder in Sync Favorites Through This Shared Folder, or find it with
Browse for Shared Folder. Do the same on each device. An empty field turns syncing off.

Each device writes one file of its own there, named `blindradio-favorites-` and a code, and reads the others. It looks
when it starts, shortly after you change your stations, and every minute. The first time, the favorites of all
devices are put together. After that, a favorite you add, edit or remove on one goes the
same way on the others. If two devices change the same one, the newest change wins, so their clocks should be right.

The order of favorites and empty folders are not synced, nor are collections and settings. If Favorites is
suddenly empty on a device, BlindRadio takes that for lost data and brings them back, so removing
all of them at once does not last. The files hold names and addresses as plain text: anyone who can
open the folder can read them, along with any password inside a station's address.

## Importing

Ctrl+I imports a playlist into Custom Stations as a folder named after the file; Ctrl+Shift+I
imports it as a collection named after the file. The playlist's groups become subfolders —
a group written as a path (News / World) becomes subfolders inside subfolders — and
its order is kept. M3U, M3U8, M3U Plus, PLS, XSPF and ASX files are read. Local files and addresses that
are not HTTP are counted as skipped.

A whole folder of playlists imports at once. File > Import Folder of Playlists picks a folder
and files it in Custom Stations as a folder named after it; Import Folder of Playlists as
Collection makes a collection named after it instead. Every playlist file in the folder
becomes a folder named after the file, and each subfolder on disk becomes a folder holding
its own playlists. A station already in the collection, from an earlier import or another
file, is counted as had and lands only once. Other files are passed over.

BlindRadio plays HLS and MPEG-TS streams as well as ordinary internet radio, taking the audio
from channels that also carry video. The audio can be AAC, including DVB's LATM carriage, MP3,
MP2, AC-3 or E-AC-3, with surround mixed down to stereo. HLS can be in TS or fragmented MP4 and
encrypted with AES-128. DRM, such as SAMPLE-AES or FairPlay, answers `Unsupported format`.

Opus and Vorbis streams, which send song titles in their own tags, show them like any other.
When you tune in, BlindRadio shows and announces stream titles once audio starts.

## Buffers

The Playback tab of Settings (Ctrl+Comma) has three buffer settings. Each is a text field you can type any number
into, followed by a slider that moves with it. Lower numbers play closer to live; higher ones ride
out a poor connection. A change applies to the next station you open, and the start buffer and
refill limit also apply to the one playing.

- Start buffer: audio held before a station starts, 0 to 30000 milliseconds. The default is 1000.
- Refill limit after dropouts: a stream that keeps running dry must refill more each time before
  it sounds again, up to this many seconds, 1 to 120. The default is 15.

BlindRadio also watches how evenly each station's server sends. Some send in fits: a burst, then
several seconds slower than real time, then a catch-up. For those, BlindRadio learns how far the
stream has fallen behind, and remembers it for next time, also after a restart. It keeps that much
audio in hand and a quarter more when it starts, refills or switches to the station, up to the
refill limit. Such a station takes a few seconds longer to start, then plays through. The first
time you listen it may pause once while BlindRadio learns. After each listen of ten minutes or
more that never falls as far behind, the remembered amount shrinks a little. Stations that send
evenly start as quickly as before.
- HLS segments behind live: where a live HLS stream starts, 1 to 10 segments back from the newest.
  The default is 2. At 1 a segment can arrive only just in time, so it can stutter.

Many stations send up to about 15 seconds of audio the moment you connect, so playback starts that
far behind the broadcast and stays there. Live in BlindRadio means what you would hear without
going back: F5, F6, F7 and "behind live" all count from there, so that burst is not counted.

For one stream right now, File → Open URL plays an address you paste without adding it
anywhere — handy for a quick listen or testing a stream. It still appears under Recently
Played, and from there it can be favorited or added to a collection like any station.

Open URL and Add Custom Station also accept station page links from radio.net, TuneIn,
Radio Garden, Zeno.FM, Streema (including language subdomains such as fr.streema.com), and Live Online Radio.
Paste the page's address where you would put a stream URL. BlindRadio looks up the station's
stream when you play it. Saved stations keep the page link, so a changed stream address can
be found again. These links also work with Name Automatically. A station that is offline or
unavailable in your country can still fail to play.

YouTube and Twitch live streams work the same way: paste the link to the video, the channel's live
page or the Twitch channel, and BlindRadio plays only the audio. The first time, it downloads
two helper programs, yt-dlp and Deno, about 60 MB for YouTube, and says so while it does. Twitch
needs only yt-dlp. They are kept up to date on their own, in BlindRadio's folder under your local
cache, not in your settings. A link to a channel that is not on the air says Not live, and an
ordinary video that is not a live stream says the same. Finding a stream takes a few seconds, so
hiss plays until it starts. Twitch ads play like the rest of the stream.
If YouTube requires sign-in during detection or playback, open the stream in your browser.

When you only have a web page with a player on it, File → Detect Audio Stream on Page… finds the
address for you. Type or paste the page's address and press Enter. BlindRadio reads the page, its
frames and its scripts, including stream paths such as `/live.mp3` and `./live.m3u8`.
If the page declares a base URL, BlindRadio uses it to resolve relative links.
It can also find MPEG-TS links and resolve Football360 live pages through their player feed.
The feed must be available from your connection.
It follows a station site's Listen Live links and pop-up players one step, and reads the players
many North American stations use: Triton (`player.listenlive.co`) lists each open stream of the
station, and SecureNet Cirrus gives its lasting stream address, not one that expires.
iHeartRadio station sites (`kube933.iheart.com`) and live pages (`iheart.com/live/z100-1469/`)
give that station's own stream, as Browse lists it, not the other stations their news pages feature.
A typed address with no `http://` in front, such as `radio.example:8000`, is tried over HTTP when
the secure connection fails. Enter an Icecast or SHOUTcast server address to list the streams
it publishes.
The dialog shows and announces progress, the result count, or an error.
It checks for playable audio at candidate addresses. Refresh repeats the scan while keeping
the last results visible and returning to the selected stream when it is still available. The
first one plays, as in Search. Enter plays, and the Applications key offers the usual station menu,
so a stream can be favorited, filed in a collection or copied with Copy Stream URL. If what you
paste is already a stream, it is listed alone. Players from Global Player, RadioPlay and Radio.co are read
too. When a server says how many people are listening, the count is in the row.
BlindRadio first reads the page without running it. If that finds nothing, it opens the page in a
hidden, muted copy of Chrome or Edge, presses its play buttons and lists what starts to play. That takes up to
20 seconds and uses a fresh, temporary profile without your sign-ins or cookies. Without Chrome or
Edge this step is skipped. It also looks for stations in Moondust that have this page as their home page.
If none of this helps, it says `No audio streams found on this page`. A page that cannot be read within 90 seconds says "Timed out". Every stream that plays is listed, however many there are: a server with 300 takes about half a minute.

## Flat playlist view

Choose **Toggle Flat Playlist View** from the Stations menu to hide or restore
folders in the current playlist. Each playlist remembers its own view. Flat
view follows the imported file order. Stations outside that order follow in
library order. Switch to grouped view to move stations within their folders.

For an older SerrebiRadio import, choose **Get SerrebiRadio Stations** to recover
the current file order. For another older playlist, reimport its source file
into the same collection. Existing entries keep their folders and the import
updates their order in flat view.

BlindRadio follows the SerrebiRadio list by itself: at start and every six hours it asks
whether the list changed, and downloads it only when it has. New stations arrive in the
SerrebiRadio collection, and BlindRadio says how many. Nothing is removed. A deleted
SerrebiRadio collection stays deleted; Get SerrebiRadio Stations brings it back.

## Exporting

File > Export Current Playlist exports the selected playlist, Export All Playlists exports
all collections including Custom Stations, and Export Favorites exports Favorites. Each
opens a save dialog and preserves folders in the M3U file.

File > Export Current Playlist to Folder writes the selected playlist as a folder of
playlists instead of one file. Pick where it goes: a new folder named after the playlist is
made there, never over an old one (a second export is named Jazz (2)). Each top folder of
the playlist becomes its own M3U file, its subfolders as groups, and stations outside any
folder go in a file named after the playlist. With All Lists showing, each collection becomes
a file. Importing that folder as a collection brings the same folders back.

Favorites and Collections each have an Export button that writes an M3U through a save dialog.
The main window's tree exports too: a station from its menu, and a folder — a directory,
a subdirectory, or a whole collection in the All Lists view — from the folder's own menu,
with everything under it written as M3U groups — a subfolder's group is its full path
(News / World) — the way Browse exports them, so importing the file rebuilds the same
folders.

## Your own stations

Ctrl+N adds a station: a name and a stream URL. Anything but an http or https URL is refused
with `Not a stream URL` and the window stays open. Name Automatically, here and in Edit Station,
asks the URL for the station's own name and fills it in; if it comes out odd, edit it. Add to
chooses where the station is
filed: Custom Stations, any collection or folder, or Favorites and its folders — the
default is Custom Stations. This picker is a tree: Right expands a collection or folder,
Left closes it, and Up and Down move among the visible rows. Expand only the branches
you need, select the destination, then choose OK.

Open URL, Add Custom Station and Detect Audio Stream on Page fill the URL field from
the clipboard when it holds a whole HTTP or HTTPS address. You can edit or replace it;
other clipboard text is ignored. An address copied from a web page or a chat keeps
working even when the copy carries unseen characters, such as a BOM or a
direction mark, in front of it: BlindRadio strips those before the address.
Edit Station always keeps the station's saved URL.

## Context menu

The Applications key on a station offers Play, Add to Favorites, Copy Stream URL, Add to
Collection, Edit Station and, when you have favorites folders, Add to Favorites Folder.
Edit Station holds the station's name, its info (the text after the name in the lists, which you can change or clear), its stream URL and its own settings — buffer
minutes, song recognition, scrobbling, equalizer, audio channels and metadata timing offset for that station alone; there is no separate
Station Settings dialog anymore.
Metadata Offset accepts whole seconds from -30 to 30. Leave it blank for Default, which keeps
the stream's timing. A positive value delays early metadata; a negative value moves late metadata
back. The corrected title timing drives the now-playing line, history, segment navigation and
segment recordings.
Hide Song Titles From This Station ignores the titles the stream sends: the now-playing line shows
only the station name and nothing is announced. Use it for a station whose title changes every
few seconds with a number or code in place of a song.
When a collection has folders it also offers Add to Collection Folder, which files the
station straight into one — Custom Stations' folders included, so a station found in
Search or Browse can be filed into an imported playlist's folder, the same places
Ctrl+N offers. For your own station it also offers Delete Custom Station. In the main window and
in Browse, a station in a collection also offers Delete, which takes out the copy you are on. On a
category it says `Nothing to do here`.

Add to Favorites Folder, Add to Collection Folder and Move to Folder open the same
folder tree. Right expands a branch, Left closes it, and Enter confirms the selected
destination. Escape cancels. A parent shown only to reach its subfolders cannot be
chosen unless that parent is also an available destination.

In Browse, a directory's folder, such as Celine Dion under By Genre in Online Radio Box, offers
Add to Favorites, Add to Collection (with New Collection), Add to Favorites Folder and Add to
Collection Folder. Each adds the whole folder: it arrives as a folder of that name with its
stations and subfolders inside, loaded or not, and you hear how many stations came. Adding it
again, or a folder of the same name, brings only what is new into the one already there. One
add stops at 5000 stations and says so.

A folder filed this way remembers the directory folder it came from, and can be brought up to
date. On the folder's context menu, in Browse or in the main window, Update from Directory reads
that directory folder again: stations it has added arrive, in the same subfolders, and a station
whose stream address the directory changed follows it. An update never removes anything: a station
the directory dropped stays until you delete it, a name you gave a station is kept, and a station you
deleted yourself comes back if the directory still lists it. The same goes for a
whole directory: file the BlindRadio Directory itself, then update it, and every playlist inside
follows. Stations, Update Directory Folders does it for every such folder at once, wherever it sits
in your collections or favorites, and has no key until you give it one in Keyboard Shortcuts. Both
say what changed, for instance `Persian: 2 added, 0 changed`. An update reads at most 5000 stations
of a folder. A directory that is off in Settings, or that does not answer, leaves its folders as they
are. A folder of the BlindRadio Directory or Recommended Radio Streams filed in an older version
is recognised as long as it still carries the playlist's name, such as Persian. Any other old folder
needs one Add to Collection of the same directory folder to the same place from Browse: that
brings what is new and links the folder, and from then on it updates.

Station Info, on every station's menu, opens a read-only window you can read line by line and copy
from: name, info, slogan, genre, country, location, language, codec, bitrate, directory, homepage and
stream URL, whichever the station's directory gives. Radio Browser gives the most. A TuneIn station
is looked up as the window opens, so its slogan, genre, location, language and homepage join the
lines a moment later, even for a station TuneIn will not play where you are. Sample rate and channels come
from the stream itself, so they show while that station plays, and what the stream says about its
codec and bitrate wins over the directory. Station Info has no key until you give it one in Keyboard Shortcuts.

Playing Station Info opens the same window for the station you hear, wherever the focus is. Use it for
a station you played from Search or Browse that is not in the main window. It is in the Playback menu,
and in the context menu of stations and folders while something plays. You can give it a key too.

## Sound card

Playback, Audio Device lists the default device and every output device, with the active
one checked. If a device disappears the app says `Device lost. Using default.` and keeps playing
through the default. If no device can open at all — unplugged, disabled, or a machine with no
sound hardware — the app still opens and runs without sound, and moves playback to a real
device by itself as soon as one can open.

## Equalizer

Ctrl+E opens the equalizer: Preset, ten frequency sliders from 60 Hz to 16 kHz, Preamp,
Enable Preamp and Enabled. Moving a band, moving the Preamp or
choosing a preset only changes the values and reads the bands — Enabled and Enable
Preamp stay exactly as you left them, so arrowing through presets or sliders to
compare them never switches anything on; check the boxes yourself to hear a change. The presets include None,
Techno, Soft Rock, Soft, Ska, Rock, Reggae, Pop, Party, Loudness, Live, Large Hall, Laptop Speakers
and Headphones, Full Treble, Full Bass and Treble, Full Bass, Dance, Club and Classical, plus Bass
Boost, Treble Boost, Bass and Treble, Voice, Warm, Clarity and Custom. Preamp has a separate
enable switch and value; saved presets keep both. The bands reach further into the middle of the spectrum than they used to,
so a preset is plainly heard on speakers as well as headphones; Loudness is the
strongest smile of the set. Loudness also levels the volume itself: it rides the
gain the way FFmpeg's dynaudnorm and mpv's normalization do, bringing quiet
stations up to the level of loud ones and hot ones down, without clipping —
near-silence is left alone, so dead air is not amplified. Leaving the Loudness
preset eases the gain back to normal.

A station can have its own equalizer. In Edit Station, Equalizer is Use Global, On or
Off. Use Global follows the Ctrl+E settings. Off plays that station with no equalizer. On
plays it through the preset you pick in Equalizer Preset, even with the equalizer off in
Ctrl+E: the built-in ones, Custom and your saved presets. If the station is playing, you hear
each choice as you move through them; OK keeps it and Cancel puts back what was there. After
that it applies each time the station starts, and moving to another station returns to that
station's setting. So a very quiet station can always play through Loudness while the
rest stay as they are. If you delete a saved preset, stations using it go back to Use
Global. Ctrl+E and the equalizer hotkey always change the global settings; when the
playing station has its own, the title of the dialog and the hotkey's message say so.

Up and Down move a band by one dB, PageUp and PageDown by one dB too, and Home and End
go to the ends. Moving a band by hand makes the preset Custom — and Custom remembers
your bands: switch to another preset and back and your tuning is still there.
To keep a tuning under your own name, type it in the Name box and choose Save Preset;
it joins the Preset list. Delete Preset removes the saved preset showing in the list.

## Audio channels

Settings, Playback, Audio Channels picks what reaches your speakers: Stereo, the normal
way; Mono, both channels mixed together on both speakers; Left Channel Only or Right
Channel Only, that one channel on both speakers, not just panned. Some feeds carry two
different programs, one on each side; Left or Right picks one of them. Mono helps with one
ear or one speaker, or a station mixed hard to one side.

A station can have its own: in Edit Station, Audio Channels is Use Global or one of the
four. If the station is playing you hear each choice at once; OK keeps it and Cancel puts
back what was there. A change eases in over a moment, so it never clicks. Recordings keep
the stream's own channels.

## Playback speed

Playback, Playback Speed plays the time-shift buffer faster or slower, from 0.5x to 2x.
Faster (Alt+Up) and Slower (Alt+Down) change the speed by 0.01x each time.
Normal Speed (Alt+Home) goes back to 1x. Each key says the new speed, such as `Speed 1.01x`.
BlindRadio remembers the speed after a restart.

- Faster catches up on a program you went back in. When playback reaches live, it plays at
  normal speed, because nothing newer has arrived yet. The speed stays set, and works again
  the next time you go back.
- Slower falls behind live from where you are, and the buffer keeps recording behind you.
  Go to Live (F8) jumps back to the broadcast; at a slow speed it then falls behind again.
- Speed needs time-shift playback, which is on unless you turned it off on the Playback tab.

By default, speed keeps voices at their own pitch. BlindRadio cuts the audio into short
overlapping pieces and lines each one up with the last, the same method as SoundTouch and
web browsers' playback speed. It runs inside the audio path, with no extra buffering. Settings, Playback
tab, Speed keeps the pitch: turn it off for tape speed, where pitch moves with speed, like a
cassette deck played faster. Some stations speed songs up a little that way, because many
listeners like the brighter sound.

## Collections

Ctrl+L lists Custom Stations and every collection as a tree, folders included. New Folder
makes a folder inside the focused one. F2 renames a collection or a folder, Delete deletes it
after asking, Delete on a station removes it, Alt+Up and Alt+Down reorder, Shift+Up and
Shift+Down move a folder among its siblings, a station's context
menu moves it between folders, and the Applications key on a collection adds every station of
one collection to another. Ctrl+Shift+L adds the focused station to a collection, or the playing one when no row is
focused.

Stations can also be copied between places: Copy Station on a station's context menu (or
Ctrl+C) copies it — any station, including one found in Browse or a directory — Cut Station
(Ctrl+X) marks it to move, and Paste Station (Ctrl+V) puts it beside the focused station, or
into the folder or collection the Applications key was pressed on. Pasting a cut station into
another folder of its own collection moves it there; a plain copy leaves the original where
it was. Ctrl+C and Ctrl+X work only on a station: on a folder they say so and change nothing. Copy
Stream URL, Add to Favorites, Add to Collection and Edit Station also do nothing on a folder. Paste into Favorites works the same way from the Favorites window.

## Song history

Ctrl+Y shows what played: the station's published history when it has one, with when each song
played, otherwise what you have heard since you tuned in. Copy and Enter copy the focused song.

Published history comes from the station's own list where one exists: iHeartRadio, SomaFM,
StreamTheWorld stations, Live365, laut.fm, AzuraCast stations, BBC, KEXP and Radio Paradise.
These usually cover hours. Online Radio Box continues from there, up to a week back. It is used
only when it clearly lists the same station: the same stream, or the same name in the same
country. So some stations have no history, and some of what it lists is not a song, such as a
show's name. Times on its older rows can be an hour out across a clock change.

## Recording

Ctrl+R starts and stops a recording of the playing station; files land in the recordings
folder, in the format Settings chooses. Original, WAV, MP3 and FLAC capture the station's
live feed while you pause, rewind or seek through the time-shift buffer. Use Pause
Recording to leave part of the live feed out of the file. While a recording is in progress, the window title
ends with the word Recording and Record in the Recording menu is checked. Closing the app ends a recording too, so closing (or Exit)
asks first the same way; hiding to the tray keeps recording and never asks. Changing stations does not end a recording:
it keeps recording in the background on its own stream while you listen to something
else, and only its own station goes into the file, and stopping playback leaves it running too — Ctrl+R (or the schedule's end) is
what stops it. The one exception: pressing Enter on the very station that is recording
in the background restarts its stream, so the app asks first there. The Recording menu holds it all: Record,
Pause Recording, Record Each Song to Its Own File, Write Buffer, the segment writes,
Scheduled Recordings and Open Record Folder, which opens the recordings folder.
Recording, Write Buffer writes the whole time-shift buffer — everything the station has
played since you tuned in, up to the buffer's length — to a WAV file in the same folder,
named like a recording.

The buffer also bookmarks itself. Every song or program title a station sends marks where
that segment starts, so stations that name what they play are divided up with nothing to
set. Playback, Previous Segment (Shift+F6) goes to the start of the segment you are in, or
to the one before if it only just began; Next Segment (Shift+F7) goes to the next one, and
after the last it goes back to live. Each jump says the title and how far behind live it is.

The Recording menu writes segments to their own files, in your recording format: Write
Current Segment (Ctrl+F8), Write Previous Segment (Ctrl+F6), Write Next Segment (Ctrl+F7)
and Write All Segments (Ctrl+F5), one file for each. Current, previous and next follow
where you are listening, and each says which title it took. Files land in the recordings
folder, named for the station, the title and when it played, and an earlier file is never
overwritten. The window stays free while they write, and you can change stations. The
segment still playing is written as far as it has got, and the oldest segment starts where
the buffer does.

Segments need the time-shift buffer and a station that sends titles, or song recognition.
A station that sends none says `No segments`. The boundaries carry the station's own
timing, including its Metadata Offset, so a second either side is normal, and a recognized song is marked when it is
recognized, which can be well after it began. A blank title marks nothing, so the audio
stays with the title before it.

If a recording cannot be written, for example because the disk is full, BlindRadio says so
once. When a recording, a saved buffer or a later part would reuse an existing name,
BlindRadio adds a number to keep both files. A WAV recording longer than about 6 hours continues in a second file, with part2 in its name.

Original stream format keeps the compressed MPEG audio or ADTS AAC bytes.
The file is named for the stream's real format — .mp3,
.aac or .mp2, never guessed from the station's address — and starts at a whole frame.
Header-dependent formats such as Ogg and FLAC use WAV so files are playable when
you start recording partway through the stream or split the recording by song.

Recording, Record Each Song to Its Own File is a recording mode for stations that name
their songs: while it is checked, a recording closes the current file when a new song
starts and opens one named for the station and the song, and so on until you stop the
recording. Stations that never name a song simply record as one file, as usual. Pausing
a recording carries across a song change.

Song splits use the live station titles while you listen back in the time-shift buffer.
Songs found by song recognition split the recording the same way, so with recognition
on, a station that names none of its songs still records one file per recognized song.
The boundary depends on when the station sends its song information, so a second either
side is normal.

Recording, Scheduled Recordings sets recordings up ahead of time: a station, a start time,
a duration in minutes, and Once, Daily or Weekly. Daily and Weekly keep their clock time when daylight saving changes. Add, Edit and Delete manage the list;
an entry can be switched off without deleting it. When the time comes the entry records
on its own background stream — playback is never tuned to it — and stops when the
duration is up; a recording already running by hand is never interrupted, and a Once
entry switches itself off after it has run.
Start times are your local time. The start of a recording is announced, and so is the
saved file when it ends.

Each recording entry has a Record Silently box, on by default. Since a scheduled
recording never takes over playback, silent now simply names the default way it runs:
in the background, unheard, whatever station you are listening to. Unticking it no
longer changes what you hear — the entry records in the background either way; the box
stays on the form for entries saved earlier.

The form's station list is your playlists, favourites, favourite folders and recent
stations, in name order. A new entry opens on the station your last schedule used, or
on the station playing now when there is no earlier schedule.

An entry can be an alarm instead of a recording: set its Kind to Alarm and it just plays
its station at the start time — wake up to it. Duration does not apply to alarms. An
alarm that comes due while the app is closed is not replayed later; if the app starts
within five minutes of the alarm time, it still plays. An alarm never asks a question: if
its own station is recording in the background, that recording is saved and ends.

## Sleep timer

Ctrl+1 to Ctrl+6 sleep after 15, 30, 45, 60, 90 or 120 minutes; Ctrl+0 turns it off. When it is
due, playback stops.

It can do more: Settings, Playback, When the Sleep Timer Ends offers Stop Playback, Close BlindRadio,
Put the PC to Sleep, Hibernate the PC and Turn Off the PC. The three PC choices are on Windows only.
Setting the timer then also says what it will do. When it is due, playback stops and you hear what
comes next, 15 seconds before it happens; Ctrl+0 cancels. This happens even if you stopped the radio
yourself before then, so turn the timer off if you no longer want it.

While a background or scheduled recording runs, the timer only stops playback, so the recording is
not cut off. Turning off the PC does not force other programs to close: one with unsaved work can
hold it up. Hibernate works only where Windows has it turned on; if Windows refuses, BlindRadio says so.

On Windows, BlindRadio asks the system to stay awake while playing or recording, including
background recording. The screen can still turn off and Windows can still lock. Pausing or
stopping both playback and recording restores normal automatic sleep, as does quitting.
The sleep timer releases playback's request when it stops the radio; an active background
recording still keeps its own claim. Portable ZIP and installed copies behave the same.
Choosing Sleep yourself, closing a laptop lid, or hibernating can still interrupt audio.
Windows Modern Standby can also limit these requests on battery power.
After you wake Windows, BlindRadio renews the request if playback or recording is still active.

## Settings

Ctrl+Comma opens Settings (File menu), the key most programs use. Ctrl+T, its old key, still works. It has five tabs: General, Playback, Recording, Songs,
which holds song recognition and scrobbling, and Sources. Focus starts on the tabs: Left and Right change tab, Tab moves into
the page, and Ctrl+Tab changes tab from anywhere in the window. OK saves all five.

The Sources tab has one list of directories and one of networks. Each row says on or off. Space or a double
click changes the row, and buttons under each list turn all of it on or off. A directory or network that is off leaves
Browse and Search, and new ones start on. Stations you saved from it stay in your lists and keep playing.
With Radio Browser off, Search has no genre, country or language lists and plays are not reported to it.
With Online Radio Box off, Song History no longer reaches back through it.

On Windows, the service tokens on the Songs tab are stored encrypted for your Windows account.
If you copy your data folder to another PC or account, those fields open blank; enter them again
there.

The General checkboxes are Announce Song Titles, Announce
Connection Status, Announce Actions, Announce Receiver Chat Messages, Close Lists When Playing, Play Last Station at Startup, Play a Station as
I Move to It, Hide to the System Tray When Closed, Maximize the Window at Startup, Check
for Updates Automatically (the daily update check; Help, Check for Updates always works), Report
Plays to Radio Browser, Play a Sound When a Search Is Done, and Expand All Directories in the Main Window. Report Plays is on by
default: when a station from Radio Browser has played for ten seconds, BlindRadio tells Radio
Browser which station, as its rules ask of every app, and that is what its popular lists are built
from. Radio Browser sees your IP address and the station, nothing else. With Play a Station as I Move to It off, moving
through a list only selects the station; Enter plays it. With Expand All Directories off,
the main window's directories start collapsed, so a long list opens as a short list of
directories to walk into; a directory you open or close by hand keeps its state either way.
A message after a menu command or a closed dialog waits about half a second, so your screen
reader reads the station list first and then the message, rather than cutting it off.
FM Sound Between Stations, on the Playback tab, is the soft hiss BlindRadio plays while a new station tunes in, like a dial
crossing the band, so tuning never has dead air; turn it off and the gap is silent. It plays at one fixed level, whatever the volume of the station you are tuning to, and Mute silences it. The Startup List chooses what the main list shows when the app starts: the default
stations, All Playlists, your Favorites with their folders, or one of your collections —
an imported playlist is a collection, so your own playlists can be what opens. The main list
is a tree: All Playlists shows one folder per playlist with its directories inside, in the
order you give them, and a
single playlist shows its directories directly. The Filter box above the tree narrows it
to the stations whose names contain what you type; clearing the box brings the whole tree
back. In the tree itself, typing a letter jumps to the next station starting with it, the
way lists usually work. Shift+Up and Shift+Down move the focused station, folder or, in
All Playlists, collection, as they do in Browse (Alt+Up and Alt+Down work too); not while
the Filter box has text in it. Delete on a station takes the copy you are on out of that
list, after asking. Delete on a folder or collection removes it after asking, naming how many stations go with it, and
Rename and Delete are on its context menu. Custom Stations deletes too, but cannot be
renamed; adding a custom station brings it back. A station in
one of your playlists, your favorites, or Custom Stations can be renamed and re-pointed:
Edit Station on its context menu edits its name, info and stream URL everywhere it appears.
Collections themselves are renamed in the Collections window (Rename button, or Rename on
the context menu). The time-shift options are on the Playback tab, the recording options on
the Recording tab, and the recognition and scrobbling options on the Songs tab.

The Language choice on the General tab picks the language of the whole interface,
including the standard dialog buttons. System Default follows your computer's language.
Only languages somebody has translated are listed, next to English; a change applies to
windows opened after it, and everything is in the new language the next time the app starts.

## Scrobbling

Scrobble Listened Songs on the Songs tab of Settings sends each song that plays for a minute or
more, and whose title names an artist, to ListenBrainz, Libre.fm, or both. Edit Station can turn
it on or off for one station.

ListenBrainz: paste your user token from your ListenBrainz settings page into ListenBrainz Token.
ListenBrainz Server stays blank for listenbrainz.org. For a server of your own, type its address,
such as `http://192.168.1.5:8100`. A program that offers a ListenBrainz-compatible API, such as
Maloja or Koito, works too: type the address up to the part before `/1/`, for example
`https://maloja.example.com/apis/listenbrainz`. Check ListenBrainz says whose token it is, or why
the server refused it.

Libre.fm: type your user name and password, then press Sign In to Libre.fm. BlindRadio says
whose account it signed in to and keeps only the sign-in, never the password. To sign out, clear
the user name and press OK.

## Recognizing a song when a station sends no title

BlindRadio does not use Shazam. It uses AudD, and only when you turn it on: open
Settings (Ctrl+Comma), go to its Songs tab, check Recognize Songs Without Metadata, set Recognition Service
to AudD, and paste an AudD token. A token is free from audd.io: sign up there and
copy the API token from your account. Without a token nothing is recognized, and
saving Settings with recognition on but no token says so. If AudD refuses the token, you hear why. With a token, a short
sample of the playing station is sent to AudD about every 45 seconds, which counts against your AudD allowance; the recognized
song shows where stream titles show, and Announce Recognized Songs speaks it as
it changes. Recognition can also be switched per station in Edit Station.

## When a stream drops

`Connection lost. Reconnecting.` is always spoken, then `Reconnected`, or `Failed: <station>`.
Announce Connection Status only governs playing, buffering and stopped messages.

On a saved station, open its context menu and choose Find Replacement Stream. BlindRadio checks
the saved Radio Browser entry if it has one, the station homepage, and enabled directories as
needed. Preview a result
and choose Use This Stream to confirm the change. Saved copies with the old address keep their
names and folders. Future scheduled recordings for that station use the new address.

## Updates

Copies through 0.2.79 trust the retired signing key. Their updater may offer a newer release
but reject its signature because the key differs. Download the current installer or portable
package from https://git.serrebiradio.com/serrebi/blindradio/releases/latest and install it
manually once. Keep your existing data folder when replacing a portable copy. Later updates
verify with the new key automatically.

Once a day, ten seconds after it starts, BlindRadio asks Forgejo whether a newer release is
published and offers it. Help, Check for Updates asks at once and says when there is nothing new.
Each package signature is checked against BlindRadio's update key before release and checked
again by the updater before use. A portable copy updates itself in place and keeps its data
folder. An installed copy runs the new installer. BlindRadio restarts by itself.

Help, View Changelog opens the release history in your browser, and works offline. Help, Go to
BlindRadio GitHub Page opens the project's page. Help, Report an Issue on GitHub asks for a title and a
description, then opens GitHub's new issue page with both filled in and your BlindRadio version and
system added; sign in on GitHub and press Create.

## Tray icon

The app keeps running in the tray. Ctrl+Alt+Shift+Y hides it and shows it again. The tray menu
plays or stops, plays any favorite, shows the window and exits. Closing the window exits,
unless Hide to the System Tray When Closed is set in Settings: then closing hides the window
and playback continues.

## Now playing

The now-playing line shows `Station` or `Station - Song`, with how long it has played and
the stream's format, such as `MP3, 128 kbps, 44.1 kHz, stereo`. A stream that declares no bitrate,
such as HLS, gets one worked out from its audio about four seconds in. The window title shows
the app's name and the station and song, as it always has. Ctrl+Alt+Shift+N says the
whole line whatever your announcement settings are.

When you are listening back in the time-shift buffer, the title names the song playing
at the buffer's position, not the live one; go live and it names the live song again.
Song changes are announced in the buffer too, under the same Announce Song Titles
setting as live ones: as playback moves forward through the buffer and the next song
starts, it is spoken. Moving yourself, with F6, F5 or any other jump in the buffer, is not a
song change: the song you land on is not spoken, and neither is pausing on a song.

The global hot keys work from any app. With NVDA or JAWS running, announcements are spoken
by that screen reader itself, so they reach you wherever you are working, not only in the
BlindRadio window. The status bar holds the position line — how long the station has played, live
or how far behind, whether a recording is running, and the stream's format; the station
and song stay in the title, where they do not crowd it out. On Windows it is the standard
Windows status bar control in its own borderless window along the main window's bottom
edge, so NVDA's status line command (NVDA+End) reads it like any other app's status bar,
and on Linux it is a standard part of the main window, which Orca reads the same way.

## Keyboard shortcuts

These are the defaults. Every one can be changed, cleared, or given to an action that
has none — Write Buffer, for example — in File, Keyboard Shortcuts, which lists them
under Playback, Stations, Recording and App. The menus always print the keys as they
are now.
Global Hotkeys, below, are the separate set that works from other apps.

On a Mac, Ctrl in this table is the Command key and Alt is Option. In Set Shortcut you can
also use Control, which is a key of its own there.

| Key | Action |
| --- | --- |
| Ctrl+P | Play or pause |
| Space | Play or pause, on a list, a tree or the volume slider; elsewhere Space types or presses as usual |
| Ctrl+S | Stop |
| Ctrl+M | Mute, saying `Muted` or `Unmuted`. Changing the volume while muted unmutes, saying `Unmuted` |
| Ctrl+Up, Ctrl+Down | Volume up, down |
| Ctrl+Shift+Up, Ctrl+Shift+Down | Volume up, down by 5 |
| Alt+Up, Alt+Down | Playback speed faster, slower |
| Alt+Home | Normal playback speed |
| Ctrl+D | Add to or remove from Favorites |
| Ctrl+F | Search |
| Ctrl+G | Browse |
| Ctrl+B | Favorites |
| Ctrl+H | Recently Played |
| Ctrl+L | Collections |
| Ctrl+N | Add Custom Station |
| Ctrl+I, Ctrl+Shift+I | Import, import as collection |
| Ctrl+Shift+L | Add to Collection |
| Ctrl+U | Copy Stream URL |
| Ctrl+Y | Song History |
| Ctrl+E | Equalizer |
| F5 | Jump to start of buffer |
| F6, Ctrl+Left | Skip back |
| F7, Ctrl+Right | Skip forward |
| F8, Ctrl+Shift+Right, Ctrl+J | Jump to live |
| Ctrl+Shift+Left | Jump to start of buffer |
| Shift+F6, Shift+F7 | Previous segment, next segment |
| Ctrl+F8 | Write current segment |
| Ctrl+F6, Ctrl+F7 | Write previous segment, write next segment |
| Ctrl+F5 | Write all segments |
| Ctrl+1 to Ctrl+6, Ctrl+0 | Sleep timer, off |
| Alt+1 to Alt+0 | Play favorite 1 to 10 |
| Alt+Left, Alt+Right | Previous / next station played this session |
| Alt+V | Volume slider |
| Ctrl+Comma, Ctrl+T | Settings |
| F1 | This guide |
| Escape | Close the window. Back to the one it was opened from, for Tune Receiver, Equalizer, Song History, Settings, Add Custom Station and Detect Audio Stream on Page |

## Global hotkeys

These work while BlindRadio is in the background, and File, Global Hotkeys rebinds them.
On a Mac, Ctrl in this table is the Control key and Alt is Option.

| Keys | Action |
| --- | --- |
| Ctrl+Alt+Shift+P | Play or pause |
| Ctrl+Alt+Shift+S | Stop |
| Ctrl+Alt+Shift+PageUp, PageDown | Volume up, down |
| Ctrl+Alt+Shift+Right, Left | Next, previous favorite |
| Ctrl+Alt+Shift+N | Announce what is playing |
| Ctrl+Alt+Shift+Y | Hide or show the window |
| Ctrl+Alt+Shift+E | Equalizer on or off |

A chord another program already holds is named once at startup as `Hotkey taken: <chord>`.

## Translating BlindRadio

BlindRadio's interface text lives in one template, `crates/blindradio/po/blindradio.pot`
in the source repository. To translate it, open the template in Poedit or any gettext
editor, translate, and save the result as `crates/blindradio/po/<language>.po` — for
example `de.po` or `pt_BR.po` — then send it in as a pull request. The next release
carries the new language in its Language choice; no other steps are needed. When the
app's text changes, the template is regenerated with
`cargo run -p blindradio --example gen_pot`, and existing translations are updated
against it with `msgmerge --update --backup=none --no-fuzzy-matching`.
