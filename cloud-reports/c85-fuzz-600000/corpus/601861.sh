x=b
for ((i=1;i<=3;i++)); do
  for j in a b; do
    if (( i > 1 )); then break 2; fi
    [[ $x = a* ]] && {
      (
        (
          (( n+=1 ))
          printf '<%s>\n' "4:$x" >&2
          false
          exit 0
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
    } || echo "fallback:$?"
    x+=a
  done
done
