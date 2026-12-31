x=ax
if (( $# == 0 )); then
  trap 'echo "EXIT:$?:$x"' EXIT
  (
    (
      i=0
      until (( i >= 3 )); do
        (( ++i ))
        :
        outer() {
          local x=$1
          inner() {
            local x=$1
            (( n+=1 ))
            printf '%s ' "38:$?:$x"
            [[ $x = a* ]]
            return 0
          }
          inner "$x" next || echo "caught:$?"
          echo "fn:$?:$x"
        }
        outer "$x" b
        if [[ $x = b* ]]; then break; fi
      done
      exit "$?"
    ) &
    wait
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
