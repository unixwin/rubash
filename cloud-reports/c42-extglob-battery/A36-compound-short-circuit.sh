shopt -s extglob
v=birch
[[ ( $v == @(birch|beech) && $v != +([0-9]) ) || $v == !(b*) ]]
