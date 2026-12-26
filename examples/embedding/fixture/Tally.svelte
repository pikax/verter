<script lang="ts">
  let { label, onreset }: { label: string; onreset: () => void } = $props();
</script>

<button onclick={onreset}>{label}</button>
