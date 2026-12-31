# List names using plus-p without operands
declare -i c40_number=19
declare -u c40_word=foo
declare +p | /usr/bin/grep -E '^declare [^ ]+ c40_'
