x=by
for ((i=1;i<=3;i++)); do
  x+=a
  v=$(
    outer() {
      local x=$1
      inner() {
        local v=$x
        (
          (
            (( n+=1 ))
            printf '%s\n' "62:$x"
            [[ $x = a* ]]
            exit 3
          ) &
          wait "$!"
          echo "wait:$?"
        )
        return 3
      }
      inner a "$x" || echo "caught:$?"
      echo "fn:$?:$x"
    }
    outer a b
  )
  echo "sub:$?:$v"
  if (( i > 1 )); then break; fi
done
