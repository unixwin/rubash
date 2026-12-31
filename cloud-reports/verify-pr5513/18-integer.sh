declare -i BASH_TRAPSIG=42
trap 'declare -p BASH_TRAPSIG' ERR
false
declare -p BASH_TRAPSIG
