x=b
if [[ $x = a* ]]; then
  (
    (
      outer() {
        local x=$1
        inner() {
          local x=$1
          {
            for i in 1 2 3; do
              for j in a b; do
                if (( i == 2 )); then break 2; fi
                x+=z
                printf '<%s>\n' "21:$?:$x" >&2
                (( n % 2 ))
                :
              done
            done
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
          return 3
        }
        inner b
        echo "fn:$?:$x"
      }
      outer bx
      exit 3
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
else
  echo "no:$x"
fi
exit "$?"
