x=a
trap 'echo "DEBUG:$?:$x" >&2' DEBUG
set -o pipefail
{
  i=0
  until (( i >= 3 )); do
    (( ++i ))
    echo "iter:$?:$i"
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (( n+=1 ))
        printf '%s\0' "99:$x" >&2
        echo "err:$x" >&2
        return "$?"
      }
      inner a "$x" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
    if (( i == 2 )); then break; fi
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - DEBUG
exit "$?"
