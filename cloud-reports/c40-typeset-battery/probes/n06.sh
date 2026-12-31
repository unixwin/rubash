# Detach and assign in one declaration
base=day
declare -n ref=base
declare +n ref=night
declare -p ref base
