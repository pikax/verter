<script lang="ts">
  import Tally from "./Tally.svelte";

  let points = $state(0);
  const clear = () => (points = 0);
</script>

<Tally label="Points" onreset={clear} />
<p>{points}</p>
