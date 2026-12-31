cat <<E
${unset_var:=fallback
E
echo rc=$? value=${unset_var-unset}
