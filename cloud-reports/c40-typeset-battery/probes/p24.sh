# Check which integer bindings a no-operand listing selects
declare -i c40_i=41
declare -ai c40_ai=(1 2)
c40_plain=t
declare -pi | /usr/bin/grep -E '^declare [^ ]+ c40_'
