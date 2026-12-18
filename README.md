<p align="center">
  <img src="assets/icon.svg" width="88" height="88" alt="">
</p>
<h1 align="center">Relay Radio</h1>
<p align="center">
  Everyone hears the same live set. Anyone can ask the AI DJ to change where it goes next.
</p>
<p align="center">
  <strong><a href="https://dj.sevi.sh/radio">Listen live · https://dj.sevi.sh/radio</a></strong>
</p>

## Shape the next track

Open [Relay Radio](https://dj.sevi.sh/radio) and press **Tune in**. Share the link with friends and try steering the set together. You can pick a track from the song library, chat privately for suggestions, or tap **Call DJ** for a two-way voice conversation. Confirm your choice to send just that request to the station.

You don’t need to know a song title. Try asking for a change in the room.

> “Keep the drums going, but give us something we can sing along to.”

> “Take us from house to drum and bass over the next few songs.”

> “Bring the energy down for a minute, then give us a big drop.”

**Watch the request board.** Similar ideas count as votes for the same request. The DJ weighs those votes alongside how long people have waited and what fits the current track. Requests are public, so leave personal details out.

## From request to airplay

If the room asks for a big jump in tempo, the moderator can suggest a song that bridges the gap. That’s why your spot on the board is an estimate. A countdown appears once the mixer has scheduled a transition.

Behind the broadcast, the [resident DJ](prompts/main.md) picks the music and a [transition designer](prompts/transition.md) listens to the recordings to choose where to mix them. The [audio engine](crates/dj-core) carries out the plan on the beat.

For long mashups, one [sequence designer](prompts/sequence.md) prepares the entrance and full arrangement together before either begins.

## Behind the decks

The hosted mixer is private. Here’s what happens during a vocal relay between *Levels* and *The Nights*. For 16 beats, the first song’s vocal rides over the incoming groove.

![DJ Agent with Levels playing on deck A, The Nights cued on deck B and a vocal relay scheduled](assets/deck.png)

## Run your own station

The [local mixer guide](docs/MIXER.md) walks you through installation, loading your own music and mixing your first two songs. Manual mixing and Auto DJ work without an API key.

To try the full radio experience, [enable the AI DJ](docs/MIXER.md#let-the-ai-dj-take-over) and open [localhost:7878/radio](http://localhost:7878/radio). Before opening your station to listeners, read about [public requests and voice support](docs/CALLS.md) and [hosting a station with a private mixer](docs/DEPLOY.md).

[API](docs/API.md) · [DJ controls](docs/AGENT.md) · [Stem separation](docs/STEMS.md) · [Development](docs/MIXER.md#development)
