<script setup lang="ts">
import { computed, ref } from "vue";
import TaskItem from "./TaskItem.vue";
import TaskSummary from "./TaskSummary.vue";
import type { Task } from "./types";

const tasks = ref<Task[]>([
  { id: 1, title: "Compile the templates", done: true },
  { id: 2, title: "Extract the styles", done: false },
]);

const remaining = computed(() => tasks.value.filter((task) => !task.done).length);

function toggle(id: number) {
  tasks.value = tasks.value.map((task) => (task.id === id ? { ...task, done: !task.done } : task));
}
</script>

<template>
  <main class="board">
    <h1>Tasks</h1>
    <TaskItem v-for="task in tasks" :key="task.id" :task="task" @toggle="toggle" />
    <TaskSummary :remaining="remaining" />
  </main>
</template>

<style scoped>
.board {
  color: rgb(20, 40, 60);
}
</style>
