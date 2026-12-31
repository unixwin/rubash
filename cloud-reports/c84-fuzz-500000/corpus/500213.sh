x='abBA'
shopt -s dotglob
g='z*'
printf '<%s>\n' d/*/a*$(((${u:-1} ^ 5) % 2 + 1)).* ${#x} d/$g
