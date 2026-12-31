x=ax
(
  (
    if [[ $x = a* ]]; then
      v=$(
        for ((i=1;i<=2;i++)); do
          if (( i == 2 )); then break; fi
          printf '<%s>\n' "35:$x:$1:$#"
          (( n % 2 ))
          :
        done
      )
      echo "sub:$?:$v"
    else
      echo "no:$x"
    fi
    exit 3
  ) &
  wait "$!"
  echo "wait:$?"
)
exit "$?"
