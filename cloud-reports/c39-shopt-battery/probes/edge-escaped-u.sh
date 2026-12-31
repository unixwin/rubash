shopt -u assoc_expand_once
declare -A jar
key=plum
(( jar[\$key]++ ))
declare -p jar
