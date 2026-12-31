x=a
[[ -n $x ]] && {
  {
    read -r v
    v=$(
      (
        set -m
        (
          i=0
          while (( i < 3 )); do
            (( ++i ))
            if [[ $x = b* ]]; then continue; fi
            (( n+=1 ))
            printf '<%s>\n' "45:$x:$v"
            :
            :
          done
        ) &
        wait "$!"
        echo "wait:$?"
      )
    )
    echo "sub:$?:$v"
  } 3>&1 >out 2>&3 <<<"in-$x"
  echo "fd:$?"
  while IFS= read -r v; do echo "file:$v"; done <out
} || echo "fallback:$?"
echo "end:$?:$x"
