x=a
trap 'echo "EXIT:$?:$x"' EXIT
(
  (
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      outer() {
        local x=$1
        inner() {
          local x=$1
          if [[ $x = a* ]]; then
            x+=z
            printf '%s\n' "59:$x:$v"
            [[ $x = a* ]]
          else
            echo "no:$x"
          fi
          return 0
        }
        inner "$@"
        echo "fn:$?:$x"
      }
      outer bx
      if [[ $x = b* ]]; then break; fi
      :
    done
    exit 3
  ) &
  wait -f "$!"
  echo "wait:$?"
)
