x=ab
i=0
while (( i < 3 )); do
  (( ++i ))
  for j in a b; do
    if (( i == 2 )); then break 2; fi
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        (
          (
            if [[ -n $x ]]; then
              (( n+=1 ))
              printf '%s\n' "42:$x:$1:$#"
              [[ $x = a* ]]
            else
              echo "no:$x"
            fi
            exit 3
          ) &
          wait "$!"
          echo "wait:$?"
        )
        return "$?"
      }
      ! inner b
      echo "fn:$?:$x"
    }
    outer "$x" b
    :
  done
done
