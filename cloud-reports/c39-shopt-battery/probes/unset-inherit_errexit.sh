shopt -u inherit_errexit
set -e
x=$(false; echo alive)
echo "$x"
