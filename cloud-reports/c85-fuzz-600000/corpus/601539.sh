x=ax
v=$(
  {
    outer() {
      local x=$1
      inner() {
        local x=$1
        trap 'echo "DEBUG:$?:$x" >&2' DEBUG
        (( $# == 0 )) && {
          case "$x" in
            a*)
              (( n+=1 ))
              printf '%s\0' "24:$x:$i:$j" >&2
              (( n % 2 ))
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
        } || echo "fallback:$?"
        trap - DEBUG
        return "$?"
      }
      inner a "$x"
      echo "fn:$?:$x"
    }
    outer a b
  } >>out 2>&1
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
)
echo "sub:$?:$v"
echo "end:$?:$x"
