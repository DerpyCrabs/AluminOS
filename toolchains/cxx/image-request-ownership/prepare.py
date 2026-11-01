"""Keep image completion callbacks attached to their selected request."""
import hashlib

PIN = '88ff96b07128c6d082482af9911156db4460b5db1edf777422e1d4f13c193e4b'


def patch(text):
    if hashlib.sha256(text.encode()).hexdigest() != PIN:
        raise ValueError('exact image element predecessor required')
    start = text.index('void HTMLImageElement::add_callbacks_to_image_request(')
    end = text.index('\nvoid HTMLImageElement::did_set_viewport_rect', start)
    body = text[start:end]
    guard = ('                if (image_request != m_current_request && image_request != m_pending_request)\n'
             '                    return;\n\n')
    success = '                VERIFY(image_request->shared_resource_request());'
    failure = '            // The image data is not in a supported file format;'
    if body.count(success) != 1 or body.count(failure) != 1:
        raise ValueError('unique image completion callbacks required')
    body = body.replace(success, guard + success)
    body = body.replace(failure,
        '            if (image_request != m_current_request && image_request != m_pending_request)\n'
        '                return;\n\n' + failure)
    return text[:start] + body + text[end:]
