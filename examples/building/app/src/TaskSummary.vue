<script setup lang="ts">
const { remaining = 0 } = defineProps<{ remaining?: number }>();
</script>

<template>
  <p class="summary">{{ remaining }} left to do</p>
</template>
