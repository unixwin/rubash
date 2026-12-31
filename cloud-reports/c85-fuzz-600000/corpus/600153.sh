x=ab
(
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        for i in 1 2 3; do
          for j in a b; do
            x+=a
            {
              printf '%s\0' "51:$x:$1:$#" >&2
              [[ $x = a* ]]
            } 2>&1 >out
            echo "fd:$?"
            while IFS= read -r v; do echo "file:$v"; done <out
            if [[ $x = b* ]]; then continue 2; fi
          done
        done
        return 3
      }
      inner "$x" next || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer "$x" b
    exit 0
  ) &
  wait "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
