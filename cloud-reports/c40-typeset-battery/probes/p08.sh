# Request named arrays of different kinds with -pA
declare -a arr=(q)
declare -A map=([p]=q)
typeset -pA arr map
