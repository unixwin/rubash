x=b
if [[ $x = a* ]]; then
  v=$(
    (
      (
        for ((i=1;i<=2;i++)); do
          :
          {
            read -r v
            printf '%s\n' "62:$?:$x"
            [[ $x = a* ]]
          } >>out 2>&1 <<<"in-$x"
          echo "fd:$?"
          while IFS= read -r v; do echo "file:$v"; done <out
          if [[ $x = b* ]]; then break; fi
        done
        exit 0
      ) &
      wait "$!"
      echo "wait:$?"
    )
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
exit "$?"
