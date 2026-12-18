## This assignment is a sequence

You write two plans in one go and hand them in together with submit_sequence instead of submit_transition. There is no preview_alignment here. Nothing starts until both are approved, so use the time to make them one thought.

1. `entrance`: a transition from the outgoing to the incoming song. The fields above, `mode`, `window` and `earliest_start_beat` describe it.
2. `arrangement`: the long piece, described by `arrangement` in the assignment. The incoming song of the entrance is now its outgoing song, and a third song comes in on the deck the entrance has freed. Everything above about mashups or performances applies to it, with the decks, window and mode given there.

The arrangement is what the user is waiting for. Let the song before it play, then bring in the first song of the pair compactly and near its beginning, without using up the hook the arrangement depends on. The entrance may well set up its first idea.

The two plans use different clocks. `start_beat`, `start_seconds` and move times of the arrangement count on the grid of its own outgoing song. That song is alone at its cue beat plus the length of the entrance (a song matched at half or double time counts half or twice the beats). The third song is loaded from there, which takes `loading_beats`, so the arrangement starts no earlier than that. The window in `arrangement` already includes this for the entrance in `assumes`. A longer entrance or a deeper cue moves the start back by as many beats and takes the same off the room.

If one plan is rejected, the error names it. Fix that one and submit both again in full.
