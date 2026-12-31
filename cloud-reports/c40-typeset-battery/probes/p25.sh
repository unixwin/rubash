# Select exported readonly bindings with two filter flags
declare -r c40_r=r
declare -x c40_x=x
declare -rx c40_both=b
declare -prx | /usr/bin/grep -E '^declare [^ ]+ c40_'
