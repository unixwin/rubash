(trap 'echo regular=$?; exit 3' EXIT; exit 143)
echo parent=$?
