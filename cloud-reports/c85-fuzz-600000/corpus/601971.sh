x=ab
(
  (
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        {
          read -r v
          if [[ -n $x ]]; then
            (( n+=1 ))
            printf '%s\0' "55:$x:$i:$j"
            [[ $x = a* ]]
          else
            echo "no:$x"
          fi
        } 2>out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        return 3
      }
      ! inner "$x" next
      echo "fn:$?:$x"
    }
    outer ab "$x"
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
echo "end:$?:$x"
