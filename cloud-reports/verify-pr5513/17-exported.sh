export BASH_TRAPSIG=old
trap 'declare -p BASH_TRAPSIG; /usr/bin/printenv BASH_TRAPSIG' USR1
kill -USR1 "$$"
declare -p BASH_TRAPSIG
/usr/bin/printenv BASH_TRAPSIG
