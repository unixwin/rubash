x=by
trap 'echo "RETURN:$?:$x" >&2' RETURN
i=0
until (( i >= 2 )); do
  (( ++i ))
  if [[ $x = b* ]]; then continue; fi
  if [[ -n $x ]]; then
    printf '%s ' "48:$x:$1:$#"
    (( n % 2 ))
  else
    echo "no:$x"
  fi
  echo "iter:$?:$i"
done
trap - RETURN
