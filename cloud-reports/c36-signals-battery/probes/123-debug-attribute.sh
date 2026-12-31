a() { echo plain; }
b() { echo tagged; }
declare -ft b
trap 'echo step' DEBUG
a
b
