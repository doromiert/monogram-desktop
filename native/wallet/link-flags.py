import pathlib,shlex,sys
source=pathlib.Path(sys.argv[1]);out=pathlib.Path(sys.argv[2])
args=shlex.split(source.read_text())[1:];result=[];skip=False
for arg in args:
 if skip: skip=False;continue
 if arg=='-o':skip=True;continue
 if arg.endswith('.o'):continue
 if arg.endswith('.a') or ('.so' in arg and not arg.startswith('/nix/store/')):
  installed=out/'lib'/pathlib.Path(arg).name
  if not installed.is_file():raise SystemExit('Missing native wallet archive: '+installed.name)
  arg=str(installed)
 if arg.startswith('-Wl,-rpath,') and '/build/' in arg:arg='-Wl,-rpath,'+str(out/'lib')
 if '/build/' in arg:raise SystemExit('Unexpected build path in wallet link flags: '+arg)
 result.append(arg)
(out/'link-flags.txt').write_text(shlex.join(result)+'\n')
