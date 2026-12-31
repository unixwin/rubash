x=ax
if (( $# == 0 )); then
  case "$x" in
    a*)
      {
        v=$(
          outer() {
            local x=$1
            inner() {
              local v=$x
              (
                (
                  (( n+=1 ))
                  printf '%s\n' "50:$x:$1:$#" >&2
                  :
                  exit "$?"
                ) &
                wait "$!"
                echo "wait:$?"
              )
              return 3
            }
            ! inner a "$x"
            echo "fn:$?:$x"
          }
          outer ab "$x"
        )
        echo "sub:$?:$v"
      } >>out 2>&1
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
