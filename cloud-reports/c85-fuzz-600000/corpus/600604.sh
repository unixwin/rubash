x=ab
trap 'echo "DEBUG:$?:$x"' DEBUG
set -o pipefail
{
  i=0
  while (( i < 3 )); do
    (( ++i ))
    :
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (( n+=1 ))
        printf '%s\0' "63:$x"
        false
        return 0
      }
      inner a "$x"
      echo "fn:$?:$x"
    }
    outer a b
    if (( i == 2 )); then continue; fi
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - DEBUG
