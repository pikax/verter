<script setup lang="ts">
import type { Task } from "./types";

defineProps<{ task: Task }>();
const emit = defineEmits<{ toggle: [id: number] }>();
</script>

<template>
  <button
    class="item"
    :class="{ done: task.done }"
    :data-task="task.id"
    @click="emit('toggle', task.id)"
  >
    {{ task.title }}
  </button>
</template>

<style scoped>
.item {
  color: rgb(120, 0, 0);
}

.done {
  color: rgb(0, 120, 0);
}
</style>
