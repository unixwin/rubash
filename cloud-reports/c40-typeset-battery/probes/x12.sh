# Mark a target by applying export to its reference
raw=abc
declare -n alias1=raw
declare -x alias1
declare -p raw alias1
/usr/bin/printenv raw alias1
