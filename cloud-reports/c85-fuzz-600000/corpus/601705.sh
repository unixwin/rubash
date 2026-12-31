x=a
outer() {
  local x=$1
  inner() {
    local -i n=$#
    ! false && {
      set -o pipefail
      {
        i=0
        while (( i < 3 )); do
          (( ++i ))
          if (( i > 1 )); then break; fi
          case "$x$i" in
            [ab]*)
              (
                set -m
                (
                  (( n+=1 ))
                  printf '%s ' "48:$x:$i:$j"
                  [[ $x = a* ]]
                ) &
                wait
                echo "wait:$?"
              )
            ;;
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          echo "iter:$?:$i"
        done
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    } || echo "fallback:$?"
    return 0
  }
  inner "$@"
  echo "fn:$?:$x"
}
outer ab "$x"
