x=ab
i=0
until (( i >= 2 )); do
  (( ++i ))
  for j in a b; do
    if (( i > 1 )); then break 2; fi
    set -o pipefail
    {
      {
        case "$x$1" in
          a*|b*)
            (( $# == 0 )) && {
              outer() {
                local x=$1
                inner() {
                  local -i n=$#
                  x+=z
                  printf '<%s>\n' "11:$x:$v"
                  [[ $x = a* ]]
                  return 3
                }
                ! inner b
                echo "fn:$?:$x"
              }
              outer a b
            } || echo "fallback:$?"
          ;;
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
      } &>out
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    x+=a
  done
done
echo "end:$?:$x"
