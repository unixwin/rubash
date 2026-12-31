# Disable a nameref and update its former target independently
word=red
declare -n link=word
typeset +n link
link=blue
declare -p link word
