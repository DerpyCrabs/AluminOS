import importlib.util,os,sys,unittest
from pathlib import Path
sys.dont_write_bytecode=True
spec=importlib.util.spec_from_file_location('isolated_desktop',Path(__file__).resolve().parents[2]/'scripts/test-desktop-input-isolated.py')
isolated=importlib.util.module_from_spec(spec);spec.loader.exec_module(isolated)

class Isolation(unittest.TestCase):
    def test_mode_ack_does_not_authorize_the_previous_scanout_or_viewport(self):
        serial='output-mode width=2366 height=1273 viewport=960x604\nShell viewport view=2 width=2366 height=1273\n'
        self.assertTrue(isolated.mode_geometry_matches(serial,2366,1273,(2366,1273)))
        self.assertFalse(isolated.mode_geometry_matches(serial,2366,1273,(640,480)))
        self.assertFalse(isolated.mode_geometry_matches(serial.replace('view=2 width=2366','view=2 width=640'),2366,1273,(2366,1273)))
        self.assertFalse(isolated.mode_geometry_matches(serial.replace('output-mode width=2366','output-mode width=23660'),2366,1273,(2366,1273)))
    def test_existing_namespace_is_rejected_before_any_spawn(self):
        with self.assertRaises(ValueError):isolated.namespace_guard(None)
        with open('/proc/self/ns/net','rb') as parent:
            with self.assertRaises(ValueError):isolated.namespace_guard(parent.fileno())
    def test_virtual_display_never_inherits_personal_desktop_endpoints(self):
        original={'DISPLAY':':0','WAYLAND_DISPLAY':'wayland-1','DBUS_SESSION_BUS_ADDRESS':'personal',
            'LD_PRELOAD':'personal','LD_AUDIT':'personal','ALUMINOS_DERP_ORIGIN':'personal'}
        env=isolated.isolated_environment(Path('/private-run'),original)
        self.assertEqual(env['DISPLAY'],':199');self.assertEqual(env['GDK_BACKEND'],'x11')
        for key in ('WAYLAND_DISPLAY','DBUS_SESSION_BUS_ADDRESS','LD_PRELOAD','LD_AUDIT','ALUMINOS_DERP_ORIGIN'):
            self.assertNotIn(key,env)
        for key in ('XDG_RUNTIME_DIR','XDG_CACHE_HOME','XDG_CONFIG_HOME','XDG_DATA_HOME','XAUTHORITY'):
            self.assertTrue(env[key].startswith('/private-run/'))
        self.assertEqual(original['DISPLAY'],':0')

if __name__=='__main__':unittest.main()
