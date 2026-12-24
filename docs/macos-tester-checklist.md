# Checklist tes KAGE di Mac (sekitar 10 menit)

Butuh: Mac Apple Silicon (M1 ke atas), macOS 13 atau lebih baru, headphone, dan satu teman di Discord.

## 1. Pasang (3 menit)

- [ ] Pasang **BlackHole 2ch** dari https://existential.audio/blackhole/ lalu restart Mac kalau diminta.
- [ ] Buka file DMG, seret **KAGE** ke Applications. Klik kanan KAGE → **Open**.
      Kalau diblokir: System Settings → Privacy & Security → **Open Anyway**.
- [ ] Izinkan **Screen & System Audio Recording** dan **Microphone**, lalu keluar (Cmd+Q) dan buka KAGE lagi.

## 2. Discord (3 menit)

- [ ] Tab **Soundboard**: tambahkan satu suara, beri hotkey **Option+1**, nyalakan **Virtual Mic**.
- [ ] Discord → Voice & Video → Input Device: **BlackHole 2ch**. Output tetap headphone.
- [ ] Bicara. Teman mendengar suara lu jernih, tanpa putus?  ya / tidak
- [ ] Klik jendela lain, tekan **Option+1**. Teman dan lu sama-sama mendengar suaranya?  ya / tidak
- [ ] Tekan **Option+1** lagi: suara berhenti. Mainkan lagi, tekan **Option+0**: berhenti.  ya / tidak
- [ ] Nyalakan **AI Denoise**, mengetik sambil bicara. Suara ketikan hilang untuk teman?  ya / tidak

## 3. Klip (3 menit)

- [ ] Nyalakan buffer, putar video YouTube, bicara, tekan **Option+1**, lalu **Option+C**.
- [ ] Buka klipnya. Ada suara lu, YouTube, dan soundboard, masing-masing sekali tanpa gema?  ya / tidak
- [ ] Suara di klip mulus, tanpa putus-putus pendek?  ya / tidak
- [ ] Diamkan layar dan mouse 15 detik sambil tetap bicara, lalu **Option+C**. Klipnya tersimpan?  ya / tidak
- [ ] Nyalakan filter audio per aplikasi (Exclude, pilih browser). Tekan **Allow** saat macOS bertanya.
      Simpan klip lagi: YouTube hilang, suara lu dan soundboard tetap ada?  ya / tidak

## 4. Cabut headphone (1 menit)

- [ ] Saat Virtual Mic menyala, cabut atau putuskan headphone, lalu sambungkan lagi.
      Suara soundboard kembali sendiri dalam beberapa detik?  ya / tidak

Kalau ada yang "tidak": keluar dari KAGE, buka Terminal, jalankan perintah ini, ulangi langkahnya,
lalu kirim juga file `kage.log` di Desktop:

    open --stderr ~/Desktop/kage.log -a KAGE

Kirim ke gw: jawaban di atas, klipnya, model Mac, versi macOS, dan tangkapan layar tab Soundboard
dan Telemetry kalau ada yang "tidak".
