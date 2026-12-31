x=by
set -T
trap 'echo "RETURN:$?:$x"' RETURN
(( $# == 0 )) && {
  outer() {
    local x=$1
    inner() {
      local x=$1
      (
        (
          i=0
          while (( i < 3 )); do
            (( ++i ))
            (( n+=1 ))
            printf '<%s>\n' "64:$x"
            [[ $x = a* ]]
            if (( i > 1 )); then break; fi
            :
          done
          exit 0
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    }
    inner "$x" next && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} || echo "fallback:$?"
trap - RETURN
echo "end:$?:$x"
