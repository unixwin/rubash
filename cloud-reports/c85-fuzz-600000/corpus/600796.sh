x=ab
(
  (
    if (( $# == 0 )); then
      i=0
      while (( i < 3 )); do
        (( ++i ))
        if [[ $x = b* ]]; then continue; fi
        trap 'echo "EXIT:$?:$x"' EXIT
        outer() {
          local x=$1
          inner() {
            local v=$x
            (( n+=1 ))
            printf '<%s>\n' "97:$x:$1:$#"
            echo "err:$x" >&2
            return "$?"
          }
          inner b && echo "yes:$x"
          echo "fn:$?:$x"
        }
        outer "$x" b
        :
      done
    else
      echo "no:$x"
    fi
    exit 3
  ) &
  wait
  echo "wait:$?"
)
exit "$?"
