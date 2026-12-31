x=ab
[[ -n $x ]] && {
  (
    (
      trap 'echo "EXIT:$?:$x"' EXIT
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        v=$(
          (( n+=1 ))
          printf '%s ' "11:$x"
          [[ $x = a* ]]
        )
        echo "sub:$?:$v"
        if [[ $x = b* ]]; then continue; fi
        :
      done
      exit 0
    ) &
    wait
    echo "wait:$?"
  )
} || echo "fallback:$?"
echo "end:$?:$x"
